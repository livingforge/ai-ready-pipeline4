"""Draws tables of the picture corpus as real engines show them: pages shown
by headless Chrome (`webtable`) and table widgets of Qt (`qttable`), each
with the record of what it shows and a workbook that holds the picture.

    python build/structure_evaluation/gen_rendered_tables.py OUT [--only webtable|qttable] [--count N] [--pydeps DIR]

writes OUT/pictures/images/ID.png (or .jpg), OUT/pictures/truth/ID.json and
OUT/pictures/docs/ID.xlsx, as gen_pictures.py does, and leaves the pages and
pictures on the way in OUT/pictures/build. Each table is made from its ID
alone; the engines draw text with their own smoothing, so a picture drawn
again may differ by a few pixels from the last.

Where the cells of a table are told apart differs from the pictures
gen_pictures.py draws: lines of a pixel or less that the engine smooths,
borders lighter than the text, rows told by stripes or by a line under each,
cells spaced apart, headings set light on dark, a chosen row, the bevelled
headings and grid of a widget. The places of the cells are those the engine
reports, in pixels of the picture.

Needs Pillow, openpyxl, Google Chrome, and PySide6 (from `--pydeps` where
the interpreter has none of its own).
"""

import argparse
import html
import json
import math
import os
import random
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import corpus_common as cc  # noqa: E402

CHROME = "C:/Program Files/Google/Chrome/Application/chrome.exe"
KINDS = ["simple", "simple", "grouped", "rowgroup", "totals", "form", "sparse", "matrix", "longtext"]
NUMERIC = ("int", "money", "percent")

# How a page sets its table apart:
#   lines     a line under each row, a darker one under the headings
#   striped   no lines; every other row of the body tinted
#   grid      a light line round every cell
#   spaced    cells apart (border-spacing), each filled
#   darkhead  headings light on a dark ground, a faint line under each row
#   card      a frame with round corners and a shadow, a faint line between rows
#   selected  a light grid, one row of the body filled as a chosen row is
#   heat      cells of the body tinted by their value, white lines between
#   bare      no lines and no fills: the columns told by their gaps alone
WEB_STYLES = ["lines", "lines", "striped", "striped", "grid", "grid", "spaced", "darkhead", "card", "selected", "heat", "bare"]
WEB_FONTS = ["Yu Gothic UI", "Meiryo UI", "BIZ UDPGothic", "Meiryo", "MS PGothic", "Segoe UI"]
# The styles of Qt a widget is drawn in, and the fonts.
QT_STYLES = ["Fusion", "Fusion", "windowsvista", "windows11", "Windows"]
QT_FONTS = ["Yu Gothic UI", "Meiryo UI", "BIZ UDPGothic", "MS UI Gothic", "Meiryo"]

REPORT = (
    '<pre id="rects" style="display:none"></pre><script>window.addEventListener("load",()=>{'
    "const q=r=>[r.x,r.y,r.width,r.height];"
    'const o={root:q(document.getElementById("root").getBoundingClientRect()),items:{}};'
    'document.querySelectorAll("[data-i]").forEach(e=>{o.items[e.dataset.i]=q(e.getBoundingClientRect())});'
    'document.getElementById("rects").textContent=JSON.stringify(o);});</script>'
)


def numeric_columns(t):
    kinds = t.get("kinds") or []
    return {c for c, k in enumerate(kinds) if k in NUMERIC} if t["kind"] in ("simple", "sparse", "totals") else set()


def heat(value):
    """A tint for a number: light for small, deeper for large."""
    try:
        n = float(value.replace(",", "").replace("%", ""))
    except ValueError:
        return "#ffffff"
    shades = ["#fff5eb", "#fee6ce", "#fdd0a2", "#fdae6b", "#fd8d3c"]
    return shades[int(abs(n)) % len(shades)]


# ---------------------------------------------------------------------------
# Pages shown by Chrome
# ---------------------------------------------------------------------------


def web_page(rng, t):
    """The page of table `t`: its HTML, the items whose places it reports, its scale and features."""
    style = rng.choice(WEB_STYLES)
    font, size = rng.choice(WEB_FONTS), rng.choice([12, 13, 14, 15, 16])
    dsf = rng.choice([1, 1, 1.25, 1.5, 1.5, 2])
    vpad, hpad = rng.choice([4, 6, 8, 10]), rng.choice([8, 10, 12, 16])
    ground = rng.choice(["#ffffff", "#ffffff", "#ffffff", "#f6f8fa", "#fbfbf8"])
    line = rng.choice(["#dee2e6", "#d0d7de", "#cccccc", "#e5e7eb", "#bfbfbf"])
    head = rng.choice(["#f1f3f5", "#eef2f7", "#e9ecef", "#f7f7f7", "#eaf2fb"])
    css = [
        f"table.t{{border-collapse:collapse;background:#ffffff}}",
        f".t th,.t td{{padding:{vpad}px {hpad}px;text-align:left;vertical-align:middle;max-width:260px}}",
        ".t th{font-weight:600}.t .n{text-align:right}.t .c{text-align:center}",
    ]
    wrap_open, wrap_close = "", ""
    if style == "lines":
        css.append(f".t th{{border-bottom:2px solid #444}}.t td{{border-bottom:1px solid {line}}}")
    elif style == "striped":
        css.append(f".t th{{background:{head}}}.t tr.odd td{{background:#f4f6f9}}")
    elif style == "grid":
        css.append(f".t th,.t td{{border:1px solid {line}}}.t th{{background:{head}}}")
    elif style == "spaced":
        gap = rng.choice([2, 3, 4])
        tint = rng.choice(["#f2f4f7", "#eef5ee", "#f5f0e6", "#edf3fb"])
        css.append(f"table.t{{border-collapse:separate;border-spacing:{gap}px;background:transparent}}.t td{{background:{tint}}}.t th{{background:{head}}}")
    elif style == "darkhead":
        dark = rng.choice(["#2f3b4c", "#3a4750", "#1f4e79", "#444444"])
        css.append(f".t th{{background:{dark};color:#ffffff}}.t td{{border-bottom:1px solid {line}}}")
    elif style == "card":
        css.append(f".card{{display:inline-block;border:1px solid {line};border-radius:8px;overflow:hidden;box-shadow:0 2px 6px rgba(0,0,0,.12)}}")
        css.append(f".t th{{background:{head};border-bottom:1px solid {line}}}.t td{{border-top:1px solid #eeeeee}}")
        wrap_open, wrap_close = '<div class="card">', "</div>"
    elif style == "selected":
        css.append(f".t th,.t td{{border:1px solid {line}}}.t th{{background:{head}}}.t tr.sel td{{background:#cfe8ff}}")
    elif style == "heat":
        css.append(".t th,.t td{border:1px solid #ffffff}.t th{background:#e3e3e3}")
    elif style == "bare":
        css.append(f".t th,.t td{{padding:{vpad + 2}px {hpad + 6}px}}")
    items = []

    def reg(item):
        items.append(item)
        return f' data-i="{len(items) - 1}"'

    grid, rows, cols = t["grid"], len(t["grid"]), len(t["grid"][0])
    hidden, spans = cc.covered(t), {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
    numeric, keys = numeric_columns(t), t["key_cols"] or 0
    chosen = rng.randrange(t["header_rows"], rows) if rows > t["header_rows"] else None
    body = []
    if t["title"]:
        body.append(f'<div style="font-size:{size + 2}px;font-weight:600;margin:0 0 8px"{reg({"text": t["title"], "role": "caption"})}>{html.escape(t["title"])}</div>')
    body.append(wrap_open + f'<table class="t"{reg({"table": True})}>')
    for r in range(rows):
        classes = []
        if r >= t["header_rows"] and (r - t["header_rows"]) % 2 == 1:
            classes.append("odd")
        if style == "selected" and r == chosen:
            classes.append("sel")
        body.append(f'<tr class="{" ".join(classes)}">')
        for c in range(cols):
            if (r, c) in hidden:
                continue
            rs, cs = spans.get((r, c), (1, 1))
            text = grid[r][c]
            is_head = r < t["header_rows"] or (t["kind"] == "form" and c % 2 == 0)
            tag = "th" if is_head else "td"
            klass = "c" if is_head and (cs > 1 or r < t["header_rows"] and rng.random() < 0.5) else ("n" if c in numeric and not is_head else "")
            extra = ""
            if style == "heat" and not is_head and c >= max(keys, 1):
                extra = f' style="background:{heat(text)}"'
            span = (f' rowspan="{rs}"' if rs > 1 else "") + (f' colspan="{cs}"' if cs > 1 else "")
            body.append(f'<{tag} class="{klass}"{span}{extra}{reg({"text": text, "role": "cell", "at": [r, c]})}>{html.escape(text)}</{tag}>')
        body.append("</tr>")
    body.append("</table>" + wrap_close)
    if t["note"]:
        body.append(f'<div style="font-size:{size - 1}px;margin:8px 0 0"{reg({"text": t["note"], "role": "note"})}>{html.escape(t["note"])}</div>')
    pad = rng.choice([12, 16, 24])
    page = (
        '<!DOCTYPE html><html lang="ja"><head><meta charset="utf-8"><style>'
        f"html,body{{margin:0;padding:0;background:{ground}}}"
        f"body{{width:1000px;font-family:'{font}','Yu Gothic UI',sans-serif;font-size:{size}px;color:#222222;line-height:1.5}}"
        f"#root{{display:inline-block;padding:{pad}px;background:{ground}}}"
        + "".join(css) + '</style></head><body><div id="root">' + "".join(body) + "</div>" + REPORT + "</body></html>"
    )
    features = {"maker": "chrome", "rules": style, "font": font, "size": size, "scale": dsf}
    return page, items, dsf, features


def chrome(page_file, profile, dsf, shot=None):
    command = [CHROME, "--headless", "--disable-gpu", "--hide-scrollbars", "--no-first-run", f"--user-data-dir={profile}",
               "--window-size=1100,2000", f"--force-device-scale-factor={dsf}"]
    command.append(f"--screenshot={shot}" if shot else "--dump-dom")
    return subprocess.run(command + [page_file.as_uri()], capture_output=True, timeout=180)


def run_web(folder, jobs):
    """Shows each page; the picture and the places Chrome gave, by name."""
    from PIL import Image

    build = folder / "build" / "web"
    build.mkdir(parents=True, exist_ok=True)

    def one(job, lane):
        name, page, items, dsf = job
        source, shot = build / f"{name}.html", build / f"{name}.png"
        source.write_text(page, encoding="utf-8")
        profile = folder / "build" / f"chrome-profile-{lane}"
        for _ in range(3):
            shot.unlink(missing_ok=True)
            chrome(source, profile, dsf, shot)
            dom = chrome(source, profile, dsf).stdout.decode("utf-8", "replace")
            start = dom.find('<pre id="rects"')
            if shot.exists() and start >= 0:
                text = dom[dom.find(">", start) + 1 : dom.find("</pre>", start)]
                if text.strip():
                    rects = json.loads(html.unescape(text))
                    _, _, width, height = rects["root"]
                    image = Image.open(shot).convert("RGB").crop((0, 0, math.ceil(width * dsf), math.ceil(height * dsf)))
                    boxes = {int(n): [round(v * dsf) for v in box] for n, box in rects["items"].items()}
                    return name, image, boxes
        return name, None, None

    lanes = 4
    with ThreadPoolExecutor(lanes) as pool:
        done = list(pool.map(lambda k: [one(job, k) for job in jobs[k::lanes]], range(lanes)))
    for k in range(lanes):
        shutil.rmtree(folder / "build" / f"chrome-profile-{k}", ignore_errors=True)
    return {name: (image, boxes) for lane in done for name, image, boxes in lane}


# ---------------------------------------------------------------------------
# Widgets of Qt (drawn in a process of their own: `--qt SPECS BUILD`)
# ---------------------------------------------------------------------------


def qt_spec(rng, t):
    style, font = rng.choice(QT_STYLES), rng.choice(QT_FONTS)
    # The headings in the widget's own header where the table has one row of
    # them and no merge there; else every row is a row of cells.
    header = t["header_rows"] == 1 and not any(r == 0 for r, _, _, _ in t["merges"]) and rng.random() < 0.75
    spec = {
        "style": style, "font": font, "size": rng.choice([12, 13, 14, 15]), "scale": rng.choice([1, 1.25, 1.5, 2]),
        "header": header, "grid": rng.random() < 0.75, "alternate": rng.random() < 0.4,
        "selected": rng.random() < 0.3, "row_numbers": False, "numeric": sorted(numeric_columns(t)),
        "grid_colour": rng.choice([None, None, "#d0d0d0", "#e0e0e0"]),
    }
    return spec


def qt_main(specs_file, build):
    # The platform of Windows, not the offscreen one: that finds no Japanese
    # fonts and draws none of the native styles. Nothing is shown on screen.
    from PySide6 import QtCore, QtGui, QtWidgets

    Qt = QtCore.Qt
    app = QtWidgets.QApplication([])
    specs = json.loads(Path(specs_file).read_text(encoding="utf-8"))
    for name, spec, t in specs:
        app.setStyle(spec["style"])
        grid, rows, cols = t["grid"], len(t["grid"]), len(t["grid"][0])
        moved = 1 if spec["header"] else 0
        hidden, spans = {tuple(x) for x in cc.covered(t)}, {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
        widget = QtWidgets.QTableWidget(rows - moved, cols)
        font = QtGui.QFont(spec["font"])
        font.setPixelSize(spec["size"])
        widget.setFont(font)
        widget.verticalHeader().setVisible(False)
        widget.setShowGrid(spec["grid"])
        widget.setAlternatingRowColors(spec["alternate"])
        widget.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        widget.setVerticalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        widget.setWordWrap(True)
        if spec["grid_colour"]:
            widget.setStyleSheet(f"QTableWidget {{ gridline-color: {spec['grid_colour']}; }}")
        if moved:
            widget.setHorizontalHeaderLabels(grid[0])
        else:
            widget.horizontalHeader().setVisible(False)
        bold = QtGui.QFont(font)
        bold.setBold(True)
        for r in range(moved, rows):
            for c in range(cols):
                if (r, c) in hidden:
                    continue
                item = QtWidgets.QTableWidgetItem(grid[r][c])
                is_head = r < t["header_rows"] or (t["kind"] == "form" and c % 2 == 0)
                if is_head:
                    item.setFont(bold)
                    item.setBackground(QtGui.QColor("#eef1f5"))
                    item.setTextAlignment(Qt.AlignCenter if r < t["header_rows"] else Qt.AlignLeft | Qt.AlignVCenter)
                elif c in spec["numeric"]:
                    item.setTextAlignment(Qt.AlignRight | Qt.AlignVCenter)
                widget.setItem(r - moved, c, item)
                rs, cs = spans.get((r, c), (1, 1))
                if rs > 1 or cs > 1:
                    widget.setSpan(r - moved, c, rs, cs)
        widget.resizeColumnsToContents()
        for c in range(cols):
            widget.setColumnWidth(c, min(widget.columnWidth(c) + 12, 260))
        widget.resizeRowsToContents()
        if spec["selected"] and rows - moved > t["header_rows"] - moved + 1:
            widget.selectRow(random.Random(name).randrange(max(0, t["header_rows"] - moved), rows - moved))
        frame = widget.frameWidth()
        width = sum(widget.columnWidth(c) for c in range(cols)) + 2 * frame
        height = sum(widget.rowHeight(r) for r in range(rows - moved)) + 2 * frame + (widget.horizontalHeader().height() if moved else 0)
        widget.setFixedSize(width, height)
        widget.setAttribute(Qt.WA_DontShowOnScreen)
        widget.show()
        app.processEvents()
        z = spec["scale"]
        image = QtGui.QImage(round(width * z), round(height * z), QtGui.QImage.Format_RGB32)
        image.setDevicePixelRatio(z)
        image.fill(QtGui.QColor("#ffffff"))
        widget.render(image)
        image.save(str(Path(build) / f"{name}.png"))
        cells = {}
        header = widget.horizontalHeader()
        for r in range(rows):
            for c in range(cols):
                if (r, c) in hidden:
                    continue
                if r < moved:
                    at = header.mapTo(widget, QtCore.QPoint(header.sectionViewportPosition(c), 0))
                    box = [at.x(), at.y(), header.sectionSize(c), header.height()]
                else:
                    rect = widget.visualRect(widget.model().index(r - moved, c))
                    at = widget.viewport().mapTo(widget, rect.topLeft())
                    box = [at.x(), at.y(), rect.width(), rect.height()]
                cells[f"{r},{c}"] = [round(v * z) for v in box]
        (Path(build) / f"{name}.json").write_text(json.dumps(cells), encoding="utf-8")
        widget.deleteLater()
        app.processEvents()


def run_qt(folder, jobs, pydeps):
    from PIL import Image

    build = folder / "build" / "qt"
    build.mkdir(parents=True, exist_ok=True)
    specs = build / "specs.json"
    specs.write_text(json.dumps([[name, spec, t] for name, spec, t in jobs], ensure_ascii=False), encoding="utf-8")
    env = dict(os.environ)
    if pydeps:
        env["PYTHONPATH"] = os.pathsep.join(filter(None, [str(pydeps), env.get("PYTHONPATH")]))
    subprocess.run([sys.executable, __file__, "--qt", str(specs), str(build)], env=env, check=True, timeout=1800)
    out = {}
    for name, _, _ in jobs:
        cells = json.loads((build / f"{name}.json").read_text(encoding="utf-8"))
        out[name] = (Image.open(build / f"{name}.png").convert("RGB"), {tuple(map(int, k.split(","))): v for k, v in cells.items()})
    return out


# ---------------------------------------------------------------------------
# Records
# ---------------------------------------------------------------------------


def union(boxes):
    x0 = min(b[0] for b in boxes)
    y0 = min(b[1] for b in boxes)
    x1 = max(b[0] + b[2] for b in boxes)
    y1 = max(b[1] + b[3] for b in boxes)
    return [x0, y0, x1 - x0, y1 - y0]


def finish(folder, name, rng, image, t, texts, features, accept):
    import gen_pictures as gp

    suffix, more = "png", {}
    degrade = "clean"
    if rng.random() < 0.2:
        suffix, more, degrade = "jpg", {"quality": rng.randrange(50, 85)}, "jpeg"
    path = folder / "images" / f"{name}.{suffix}"
    image.save(path, **more)
    truth = {"category": "table", "kind": accept, "tables": [t], "features": {**features, "table_kind": t["kind"]}, "boxes": True,
             "id": name, "source": "picture", "file": path.name, "size": list(image.size), "degrade": degrade,
             "font": features.get("font"), "zoom": features.get("scale"), "texts": texts}
    (folder / "truth" / f"{name}.json").write_text(json.dumps(truth, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    gp.host(folder, name, path)


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "--qt":
        qt_main(sys.argv[2], sys.argv[3])
        return
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--only")
    parser.add_argument("--count", type=int)
    parser.add_argument("--pydeps", type=Path, help="a folder holding PySide6, where the interpreter has none of its own")
    args = parser.parse_args()
    folder = args.out.resolve() / "pictures"
    for sub in ("images", "truth", "docs"):
        (folder / sub).mkdir(parents=True, exist_ok=True)
    made = 0
    if not args.only or "webtable".startswith(args.only):
        jobs, tables = [], {}
        for n in range(1, (args.count or 60) + 1):
            name = f"webtable-{n:03}"
            rng = random.Random(name)
            t = cc.make_table(rng, rng.choice(KINDS), max_cols=6, max_rows=8)
            page, items, dsf, features = web_page(rng, t)
            jobs.append((name, page, items, dsf))
            tables[name] = (rng, t, items, features)
        shown = run_web(folder, jobs)
        for name, (rng, t, items, features) in tables.items():
            image, boxes = shown[name]
            if image is None:
                print("not made:", name)
                continue
            texts, cells = [], []
            for n, item in enumerate(items):
                if item.get("table"):
                    t["box"] = boxes[n]
                elif item["role"] == "cell":
                    cells.append(boxes[n])
                    if item["text"]:
                        texts.append({"text": item["text"], "box": boxes[n], "role": "cell"})
                else:
                    texts.append({"text": item["text"], "box": boxes[n], "role": item["role"]})
            t["rules"] = features["rules"]
            accept = ["table", "text"] if features["rules"] in ("lines", "striped", "bare") else ["table"]
            finish(folder, name, rng, image, t, texts, features, accept)
            made += 1
    if not args.only or "qttable".startswith(args.only):
        jobs, tables = [], {}
        for n in range(1, (args.count or 40) + 1):
            name = f"qttable-{n:03}"
            rng = random.Random(name)
            t = cc.make_table(rng, rng.choice(KINDS), max_cols=6, max_rows=8)
            # A widget shows no title and no note of its own.
            t["title"], t["note"] = None, None
            spec = qt_spec(rng, t)
            jobs.append((name, spec, t))
            tables[name] = (rng, t, spec)
        drawn = run_qt(folder, jobs, args.pydeps)
        for name, (rng, t, spec) in tables.items():
            image, cells = drawn[name]
            texts = [{"text": t["grid"][r][c], "box": box, "role": "cell"} for (r, c), box in sorted(cells.items()) if t["grid"][r][c]]
            t["box"] = union(list(cells.values()))
            rules = ("grid" if spec["grid"] else "nogrid") + ("-alternate" if spec["alternate"] else "") + ("-selected" if spec["selected"] else "")
            t["rules"] = rules
            features = {"maker": "qt", "rules": rules, "style": spec["style"], "font": spec["font"], "size": spec["size"], "scale": spec["scale"], "header": spec["header"]}
            accept = ["table"] if spec["grid"] else ["table", "text"]
            finish(folder, name, rng, image, t, texts, features, accept)
            made += 1
    print(f"{made} pictures in {folder}")


if __name__ == "__main__":
    main()
