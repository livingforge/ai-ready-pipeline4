"""Makes the hold-out picture corpus: pictures of other makes than those of
gen_pictures.py (which draws everything itself, from few words), each with a
record of what it shows in the form evaluate.py reads, and a workbook that
holds the picture so ARP imports it.

    python build/structure_evaluation/gen_holdout_pictures.py OUT [--only PREFIX] [--count N]

Makers (the first word of an ID, and `features.maker`):
    web     HTML shown by headless Edge: tables, screens of real controls,
            text, marked words, boxes to tick. Places are those the page
            itself reports for its elements.
    mpl     charts drawn by matplotlib (values, colours and the range of
            the axis are read back from what was drawn), and graphs the
            contract says are not read as values (category `graphic`)
    excel   charts of Excel, exported by Excel (colours and the range of
            the axis are read back from Excel)
    ppt     diagrams of PowerPoint shapes and lines, exported by PowerPoint
    real    photographs and renderings of C:/Windows/Web, and drawn
            graphics that are neither text nor a diagram

writes OUT/pictures/images/ID.png (or .jpg), OUT/pictures/truth/ID.json and
OUT/pictures/docs/ID.xlsx; what the makers need on the way stands in
OUT/pictures/build. Every picture is made from its ID alone. Needs Pillow,
numpy, openpyxl, matplotlib, python-pptx, the Windows fonts, Edge and
desktop Excel and PowerPoint.
"""

import argparse
import html
import json
import math
import random
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

sys.path.insert(0, str(Path(__file__).parent))
import holdout_words_pictures as w  # noqa: E402
from gen_pictures import host  # noqa: E402

EDGE = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"
FONT_DIR = "C:/Windows/Fonts/"
E = html.escape

# How a finished picture may be spoiled, by what must still be told of it:
# `colour` keeps the colours a record names.
POOLS = {
    "plain": ["clean"] * 12 + ["jpeg", "jpeg", "small", "blur", "gray", "tint", "tint", "mono"],
    "screen": ["clean"] * 12 + ["jpeg", "small", "blur", "gray", "tint"],
    "colour": ["clean"] * 12 + ["jpeg", "jpeg", "small", "blur"],
    "clean": ["clean"],
}
TINTS = [(255, 244, 214), (226, 240, 255), (238, 236, 222), (255, 232, 232)]


def scale_boxes(node, k):
    if isinstance(node, dict):
        for key, value in node.items():
            if key == "box" and isinstance(value, list) and len(value) == 4:
                node[key] = [round(n * k) for n in value]
            else:
                scale_boxes(value, k)
    elif isinstance(node, list):
        for value in node:
            scale_boxes(value, k)


def finish(folder, name, image, truth, pool, suffix="png"):
    """Spoils the picture as its ID decides, and writes it, its record and
    the workbook that holds it."""
    rng = random.Random(name + "/finish")
    kind = rng.choice(POOLS[pool])
    image = image.convert("RGB")
    more = {}
    if kind == "small":
        k = rng.uniform(0.62, 0.75)
        image = image.resize((round(image.width * k), round(image.height * k)), Image.LANCZOS)
        scale_boxes(truth, k)
    elif kind == "jpeg":
        suffix, more = "jpg", {"quality": rng.randrange(35, 70)}
    elif kind == "blur":
        image = image.filter(ImageFilter.GaussianBlur(rng.uniform(0.8, 1.2)))
    elif kind == "gray":
        image = Image.fromarray((np.asarray(image).astype(float) * 0.62 + 70).astype("uint8"))
    elif kind == "tint":
        tint = np.array(rng.choice(TINTS), dtype=float) / 255
        image = Image.fromarray((np.asarray(image).astype(float) * tint).astype("uint8"))
    elif kind == "mono":
        image = image.convert("L").point(lambda v: 255 if v > 150 else 0).convert("RGB")
    if suffix == "jpg" and not more:
        more = {"quality": 88}
    path = folder / "images" / f"{name}.{suffix}"
    for other in ("png", "jpg"):
        (folder / "images" / f"{name}.{other}").unlink(missing_ok=True)
    image.save(path, **more)
    truth.update(id=name, source="picture", file=path.name, size=list(image.size), degrade=kind, boxes=True)
    truth.setdefault("texts", [])
    (folder / "truth" / f"{name}.json").write_text(json.dumps(truth, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    host(folder, name, path)


def rgb(text):
    return tuple(int(text[i : i + 2], 16) for i in (0, 2, 4))


def join(sentences):
    """Sentences as one paragraph: Latin ones with a space between."""
    return "".join(s + (" " if ord(s[0]) < 128 else "") for s in sentences).strip()


# ---------------------------------------------------------------------------
# Pages shown by Edge
# ---------------------------------------------------------------------------

WEB_FONTS = ["Yu Gothic UI", "Meiryo UI", "BIZ UDPGothic", "Noto Sans JP", "Yu Mincho", "MS PGothic", "Segoe UI"]
REPORT = """<pre id="rects" style="display:none"></pre><script>window.addEventListener('load',()=>{const q=r=>[r.x,r.y,r.width,r.height];const o={root:q(document.getElementById('root').getBoundingClientRect()),items:{}};document.querySelectorAll('[data-i]').forEach(e=>{o.items[e.dataset.i]=q(e.getBoundingClientRect())});document.getElementById('rects').textContent=JSON.stringify(o);});</script>"""


class Page:
    """A page: what is registered with `reg` gets its place (`box`) in the
    picture once Edge has shown the page."""

    def __init__(self, rng, width, ground="#ffffff", ink="#222222", size=None, pad=None, font=None):
        self.rng, self.width, self.ground, self.ink = rng, width, ground, ink
        self.font = font or rng.choice(WEB_FONTS)
        self.size = size or rng.choice([13, 14, 15, 16, 18])
        self.pad = pad if pad is not None else rng.choice([12, 18, 24])
        self.dsf = rng.choice([1, 1, 1.25, 1.5, 1.5, 2])
        self.css, self.body, self.items, self.texts, self.truth = [], [], [], [], {}

    def reg(self, item):
        self.items.append(item)
        return f' data-i="{len(self.items) - 1}"'

    def t(self, text, role, place=True):
        """Records a text drawn; gives the attribute that reports its place."""
        item = {"text": text, "role": role}
        self.texts.append(item)
        return self.reg(item) if place else ""

    def html(self):
        return (
            f'<!DOCTYPE html><html lang="ja"><head><meta charset="utf-8"><style>html,body{{margin:0;padding:0;background:{self.ground}}}'
            f"body{{width:{self.width}px;font-family:'{self.font}','Yu Gothic UI',sans-serif;font-size:{self.size}px;color:{self.ink};line-height:1.6}}"
            f"#root{{display:inline-block;box-sizing:border-box;max-width:{self.width}px;padding:{self.pad}px;background:{self.ground}}}"
            + "".join(self.css) + '</style></head><body><div id="root">' + "".join(self.body) + "</div>" + REPORT + "</body></html>"
        )


def edge(page_file, profile, dsf, shot=None):
    command = [EDGE, "--headless", "--disable-gpu", "--hide-scrollbars", f"--user-data-dir={profile}", "--window-size=1100,2000", f"--force-device-scale-factor={dsf}"]
    command.append(f"--screenshot={shot}" if shot else "--dump-dom")
    return subprocess.run(command + [page_file.as_uri()], capture_output=True, timeout=180)


def run_web(folder, jobs):
    """Shows each page, and writes its picture with the places Edge gave."""
    build = folder / "build" / "web"
    build.mkdir(parents=True, exist_ok=True)

    def one(job, lane):
        name, page, pool = job
        source, shot = build / f"{name}.html", build / f"{name}.png"
        source.write_text(page.html(), encoding="utf-8")
        profile = folder / "build" / f"edge-profile-{lane}"
        for _ in range(3):
            shot.unlink(missing_ok=True)
            edge(source, profile, page.dsf, shot)
            dom = edge(source, profile, page.dsf).stdout.decode("utf-8", "replace")
            start = dom.find('<pre id="rects"')
            if shot.exists() and start >= 0:
                text = dom[dom.find(">", start) + 1 : dom.find("</pre>", start)]
                if text.strip():
                    return json.loads(html.unescape(text))
        return None

    def lane(k):
        return [one(job, k) for job in jobs[k::4]]

    with ThreadPoolExecutor(4) as pool:
        answers = list(pool.map(lane, range(4)))
    made = 0
    for k in range(4):
        for (name, page, pool_name), rects in zip(jobs[k::4], answers[k]):
            if rects is None:
                print("not made:", name)
                continue
            z = page.dsf
            for n, item in enumerate(page.items):
                x, y, width, height = rects["items"][str(n)]
                item["box"] = [round(x * z), round(y * z), round(width * z), round(height * z)]
            _, _, width, height = rects["root"]
            image = Image.open(build / f"{name}.png").convert("RGB").crop((0, 0, math.ceil(width * z), math.ceil(height * z)))
            truth = {**page.truth, "texts": page.texts, "font": page.font}
            truth["features"] = {**truth.get("features", {}), "maker": "web", "scale": z, "size": page.size}
            finish(folder, name, image, truth, pool_name)
            made += 1
    return made


# -- tables -----------------------------------------------------------------


def delta(r):
    v = r.uniform(-14, 14)
    return ("▲" if v < 0 else "+") + f"{abs(v):.1f}%"


def era(r):
    return f"令和{r.randrange(6, 9)}年{r.randrange(1, 13)}月{r.randrange(1, 29)}日"


def signed(r):
    return f"{r.randrange(-9000, 42000):,}"


# (title, [(heading, a pool or a function of the generator, whether a number)]): the first column names the record.
DOMAINS = [
    ("病棟別の入院患者数", [("病棟", w.WARDS, 0), ("病床数", lambda r: f"{r.randrange(18, 61)}床", 1), ("入院中", lambda r: f"{r.randrange(9, 58)}人", 1), ("稼働率", lambda r: f"{r.uniform(55, 99.9):.1f}%", 1), ("前月比", delta, 1)]),
    ("本日の診療予約", [("受付番号", lambda r: f"R-{r.randrange(1000, 9999)}", 0), ("氏名", w.NAMES, 0), ("診療科", w.CLINICS, 0), ("予約時刻", lambda r: f"{r.randrange(8, 18)}:{r.choice(['00', '15', '30', '45'])}", 1), ("状態", ["受付済", "診察中", "会計待ち", "未来院"], 0)]),
    ("賃貸物件の一覧", [("物件名", w.HOUSES, 0), ("間取り", w.LAYOUTS, 0), ("専有面積", lambda r: f"{r.uniform(18, 96):.2f}㎡", 1), ("賃料", lambda r: f"{r.randrange(48, 320) * 1000:,}円", 1), ("最寄り駅", w.STATIONS, 0)]),
    ("有給休暇の取得状況", [("社員番号", lambda r: f"E-{r.randrange(100000, 999999)}", 0), ("氏名", w.NAMES, 0), ("等級", w.GRADES, 0), ("付与日数", lambda r: f"{r.randrange(10, 21)}日", 1), ("残日数", lambda r: f"{r.randrange(0, 40) / 2:.1f}日", 1)]),
    ("配送状況", [("伝票番号", lambda r: f"{r.randrange(1000, 9999)}-{r.randrange(1000, 9999)}-{r.randrange(100, 999)}", 0), ("発送拠点", w.HUBS, 0), ("重量", lambda r: f"{r.uniform(0.3, 29.9):.1f}kg", 1), ("配達予定", lambda r: f"{r.randrange(1, 13)}/{r.randrange(1, 29)} {r.choice(['午前', '午後', '夜間'])}", 0), ("状況", w.PARCEL, 0)]),
    ("設備点検の結果", [("設備名", w.PLANT, 0), ("点検日", era, 0), ("軸受温度", lambda r: f"{r.uniform(38, 84):.1f}℃", 1), ("振動値", lambda r: f"{r.uniform(0.4, 7.1):.1f}mm/s", 1), ("判定", w.VERDICT, 0)]),
    ("Server status", [("Host", w.HOSTS, 0), ("Region", w.REGIONS_EN, 0), ("CPU", lambda r: f"{r.randrange(2, 99)}%", 1), ("Latency", lambda r: f"{r.randrange(8, 940)} ms", 1), ("State", w.STATE_EN, 0)]),
    ("損益の比較（千円）", [("科目", w.ACCOUNTS, 0), ("当期", signed, 1), ("前期", signed, 1), ("増減", signed, 1), ("増減率", delta, 1)]),
    ("処方内容", [("薬剤名", w.MEDS, 0), ("用法", w.DOSE, 0), ("日数", lambda r: f"{r.choice([7, 14, 28, 30])}日分", 1), ("数量", lambda r: f"{r.randrange(7, 91)}錠", 1)]),
    ("Release history", [("Version", lambda r: f"{r.randrange(1, 5)}.{r.randrange(0, 20)}.{r.randrange(0, 9)}", 0), ("Date", lambda r: f"2026-{r.randrange(1, 13):02}-{r.randrange(1, 29):02}", 0), ("Change", w.CHANGES, 0)]),
]
PAIRS = [
    ("患者氏名", lambda r: r.choice(w.NAMES)), ("生年月日", lambda r: f"昭和{r.randrange(40, 64)}年{r.randrange(1, 13)}月{r.randrange(1, 29)}日"), ("診療科", lambda r: r.choice(w.CLINICS)), ("入院日", era),
    ("病室", lambda r: f"{r.choice(w.WARDS)} {r.randrange(201, 899)}号室"), ("連絡先", lambda r: f"0{r.randrange(3, 10)}0-{r.randrange(1000, 9999)}-{r.randrange(1000, 9999)}"), ("契約者", lambda r: r.choice(w.NAMES)),
    ("物件名", lambda r: r.choice(w.HOUSES)), ("賃料", lambda r: f"月額 {r.randrange(48, 320) * 1000:,}円"), ("契約期間", lambda r: f"{era(r)}から2年間"), ("管理会社", lambda r: r.choice(w.FIRMS)),
    ("Owner", lambda r: r.choice(w.NAMES[-3:])), ("Environment", lambda r: r.choice(["production", "staging", "sandbox"])), ("Last deploy", lambda r: f"2026-{r.randrange(1, 13):02}-{r.randrange(1, 29):02} 14:{r.randrange(10, 59)} UTC"),
]


def column(rng, source, rows, unique):
    if isinstance(source, list):
        if unique and rows <= len(source):
            return rng.sample(source, rows)
        return [rng.choice(source) for _ in range(rows)]
    out = []
    for _ in range(rows):
        for _ in range(30):
            value = source(rng)
            if not unique or value not in out:
                break
        out.append(value)
    return out


def make_table(rng, kind):
    """A table (see corpus_common) and which of its columns hold numbers."""
    title, columns = rng.choice(DOMAINS)
    t = {"kind": kind, "title": title if rng.random() < 0.75 else None, "note": rng.choice(w.NOTES) if rng.random() < 0.35 else None, "merges": []}
    numeric = []
    if kind == "simple":
        count = rng.randrange(3, len(columns) + 1)
        picked = [columns[0]] + sorted(rng.sample(columns[1:], count - 1), key=columns.index)
        rows = rng.randrange(3, min(8, len(picked[0][1]) if isinstance(picked[0][1], list) else 8) + 1)
        numbered = rng.random() < 0.3
        cols = [column(rng, source, rows, n == 0) for n, (_, source, _) in enumerate(picked)]
        grid = [[h for h, _, _ in picked]] + [[c[r] for c in cols] for r in range(rows)]
        numeric = [bool(n) for _, _, n in picked]
        if numbered:
            mark = rng.choice(["No.", "#", "項番"])
            grid = [[mark] + grid[0]] + [[str(r + 1)] + row for r, row in enumerate(grid[1:])]
            numeric = [True] + numeric
        t.update(grid=grid, header_rows=1, key_cols=1 + int(numbered))
    elif kind == "totals":
        head, pool = rng.choice([("診療科", w.CLINICS), ("拠点", w.HUBS), ("学級", w.CLASSES), ("設備", w.PLANT), ("Host", w.HOSTS)])
        measures = rng.sample([("件数", 1, 400), ("金額（千円）", 100, 98000), ("時間（h）", 2, 180), ("個数", 10, 5200), ("増減", -900, 900), ("Requests", 1000, 880000)], rng.randrange(2, 4))
        rows = rng.randrange(3, 7)
        names = rng.sample(pool, rows)
        values = [[rng.randrange(lo, hi) for _, lo, hi in measures] for _ in range(rows)]
        numbered = rng.random() < 0.4
        lead = 1 + int(numbered)
        grid = [(["No."] if numbered else []) + [head] + [m for m, _, _ in measures]]
        body = [([str(r + 1)] if numbered else []) + [names[r]] + [f"{v:,}" for v in values[r]] for r in range(rows)]
        sub_at = rng.randrange(2, rows) if rows >= 4 and rng.random() < 0.4 else None

        def total(label, lines):
            return [label] + [""] * (lead - 1) + [f"{sum(line[c] for line in lines):,}" for c in range(len(measures))]

        if sub_at:
            body.insert(sub_at, total("小計", values[:sub_at]))
            if lead > 1:
                t["merges"].append([sub_at + 1, 0, 1, lead])
        body.append(total(rng.choice(["合計", "総計", "計", "Total"]), values))
        if lead > 1:
            t["merges"].append([len(body), 0, 1, lead])
        grid += body
        numeric = [True] * int(numbered) + [False] + [True] * len(measures)
        t.update(grid=grid, header_rows=1, key_cols=lead, title=t["title"] and (f"{head}別の集計" if ord(head[0]) > 255 else f"Totals by {head.lower()}"))
    elif kind == "grouped":
        head, pool = rng.choice([("診療科", w.CLINICS), ("学級", w.CLASSES), ("拠点", w.HUBS), ("Host", w.HOSTS), ("物件名", w.HOUSES)])
        groups = rng.choice([
            [("令和7年度", ["計画", "実績"]), ("令和8年度", ["計画", "実績"])], [("平日", ["午前", "午後", "夜間"]), ("休日", ["午前", "午後"])],
            [("Q1", ["Jan", "Feb", "Mar"]), ("Q2", ["Apr", "May", "Jun"])], [("男子", ["人数", "平均点"]), ("女子", ["人数", "平均点"]), ("全体", ["人数", "平均点"])],
            [("入院", ["新規", "退院"]), ("外来", ["初診", "再診"])],
        ])
        rows = rng.randrange(3, 7)
        names = rng.sample(pool, rows)
        top, second = [head], [""]
        t["merges"].append([0, 0, 2, 1])
        for name, subs in groups:
            t["merges"].append([0, len(top), 1, len(subs)])
            top += [name] + [""] * (len(subs) - 1)
            second += subs
        decimal = rng.random() < 0.3
        grid = [top, second] + [[names[r]] + [f"{rng.uniform(1, 99):.1f}" if decimal else f"{rng.randrange(3, 4800):,}" for _ in second[1:]] for r in range(rows)]
        numeric = [False] + [True] * (len(top) - 1)
        t.update(grid=grid, header_rows=2, key_cols=1, title=t["title"] and (f"{head}別の実績" if ord(head[0]) > 255 else f"Results by {head.lower()}"))
    elif kind == "rowgroup":
        a, pool_a, b, pool_b, m1, m2 = rng.choice([
            ("学級", w.CLASSES, "科目", w.SUBJECTS, "平均点", "最高点"), ("病棟", w.WARDS, "勤務帯", ["日勤", "準夜勤", "深夜勤"], "看護師", "患者"),
            ("拠点", w.HUBS, "区分", ["宅配", "メール便", "クール便", "国際"], "個数", "誤配"), ("Region", w.REGIONS_EN, "Tier", ["web", "api", "db", "cache"], "Nodes", "CPU %"),
        ])
        remark = rng.random() < 0.4
        grid, at = [[a, b, m1, m2] + (["備考"] if remark else [])], 1
        for group in rng.sample(pool_a, rng.randrange(2, 4)):
            size = rng.randrange(2, min(3, len(pool_b)) + 1)
            subs = rng.sample(pool_b, size)
            t["merges"].append([at, 0, size, 1])
            for n in range(size):
                grid.append([group if n == 0 else "", subs[n], str(rng.randrange(1, 99)), str(rng.randrange(1, 480))] + ([rng.choice(["", "", "欠員1名", "要増員", "前月比 +2", "n/a"])] if remark else []))
            at += size
        numeric = [False, False, True, True] + [False] * int(remark)
        t.update(grid=grid, header_rows=1, key_cols=2, title=t["title"] and (f"{a}・{b}別の一覧" if ord(a[0]) > 255 else f"{a} and {b.lower()}"))
    elif kind == "multiline":
        rows = rng.randrange(3, 6)
        form = rng.choice(["people", "houses", "plant", "hosts"])
        if form == "people":
            heads = ["氏名・所属", "連絡先", "等級"]
            body = [[f"{n}\n{rng.choice(w.FIRMS)}", f"0{rng.randrange(3, 10)}0-{rng.randrange(1000, 9999)}-{rng.randrange(1000, 9999)}\n{rng.choice(['info', 'jinji', 'soumu', 'desk'])}{rng.randrange(10, 99)}@example.jp", rng.choice(w.GRADES)] for n in rng.sample(w.NAMES[:12], rows)]
        elif form == "houses":
            heads = ["物件名", "所在地", "賃料"]
            body = [[n, f"〒{rng.randrange(100, 999)}-{rng.randrange(1000, 9999)}\n{rng.choice(['横浜市青葉区美しが丘', '札幌市中央区北二条西', '京都市左京区下鴨', '福岡市博多区住吉'])}{rng.randrange(1, 9)}-{rng.randrange(1, 30)}-{rng.randrange(1, 20)}", f"{rng.randrange(48, 320) * 1000:,}円\n管理費 {rng.randrange(2, 15) * 1000:,}円"] for n in rng.sample(w.HOUSES, rows)]
        elif form == "plant":
            heads = ["設備名", "所見", "判定"]
            notes = ["異音なし", "軸受にわずかな発熱", "ベルトの張りを調整", "油量は規定内", "次回に部品交換", "配管に結露あり", "振動値が上昇傾向"]
            body = [[n, "\n".join(rng.sample(notes, rng.randrange(2, 4))), rng.choice(w.VERDICT)] for n in rng.sample(w.PLANT, rows)]
        else:
            heads = ["Host", "Notes", "State"]
            notes = ["Disk at 81% of quota", "Certificate renews in 12 days", "Kernel patch pending", "Replica lag under 2 s", "Failover tested 2026-03-02", "Alerts muted until Friday"]
            body = [[n, "\n".join(rng.sample(notes, 2)), rng.choice(w.STATE_EN)] for n in rng.sample(w.HOSTS, rows)]
        numeric = [False, False, False]
        t.update(grid=[heads] + body, header_rows=1, key_cols=1, title=t["title"] and {"people": "担当者の連絡先", "houses": "募集中の物件", "plant": "点検の所見", "hosts": "Host notes"}[form])
    elif kind == "form":
        pairs = [(k, f(rng)) for k, f in rng.sample(PAIRS, rng.choice([4, 6]))]
        if rng.random() < 0.5:
            grid = [[pairs[i][0], pairs[i][1], pairs[i + 1][0], pairs[i + 1][1]] for i in range(0, len(pairs), 2)]
        else:
            grid = [[k, v] for k, v in pairs[: rng.randrange(3, len(pairs) + 1)]]
        numeric = [False] * len(grid[0])
        t.update(grid=grid, header_rows=0, key_cols=None, title=None)
    else:
        raise ValueError(kind)
    return t, numeric


def covered(t):
    out = set()
    for r, c, rs, cs in t["merges"]:
        out |= {(r + i, c + j) for i in range(rs) for j in range(cs)} - {(r, c)}
    return out


def web_table(rng, name, n):
    # The looks and the kinds take turns, so that a corpus of few tables holds each of them.
    look = ["lightgrid", "darkhead", "hrules", "lightgrid", "striped", "darkhead", "sheet"][n % 7]
    kind = ["simple", "grouped", "rowgroup", "totals", "multiline", "form"][(n + n // 7) % 6]
    if look == "sheet":
        kind = ["simple", "totals"][n // 7 % 2]
    if look == "striped" and kind in ("rowgroup", "form", "grouped"):
        look = "hrules"
    t, numeric = make_table(rng, kind)
    p = Page(rng, 1060, size=rng.choice([12, 13, 14, 15, 16]))
    pad = f"{rng.choice([4, 6, 8, 10])}px {rng.choice([8, 10, 14])}px"
    line = rng.choice(["#cfd4da", "#d0d7de", "#bdbdbd", "#e0e0e0"])
    dark = rng.choice(["#2f3e55", "#37474f", "#1f4e79", "#444444", "#0b6e4f"])
    css = "table{border-collapse:collapse}td,th{padding:%s;white-space:nowrap;font-weight:normal;text-align:left;vertical-align:middle}td.n{text-align:right}th.h{text-align:center}.cap{margin:0 0 6px 2px}.note{margin:6px 0 0 2px;font-size:90%%}" % pad
    if look == "lightgrid":
        css += f"td,th{{border:1px solid {line}}}" + (f"th{{background:{rng.choice(['#f3f4f6', '#eef3f8', '#f7f3e8'])};font-weight:600}}" if rng.random() < 0.7 else "th{font-weight:600}")
    elif look == "darkhead":
        css += f"td,th{{border:1px solid {line}}}th{{background:{dark};color:#fff;font-weight:600}}"
    elif look == "hrules":
        css += f"td,th{{border-bottom:1px solid {line}}}th.h{{border-bottom:2px solid #8d949e;font-weight:600}}"
    elif look == "striped":
        css += f"th{{font-weight:700;border-bottom:2px solid {dark}}}tr.o td{{background:{rng.choice(['#f2f5f9', '#f6f6f6', '#eef7f1'])}}}"
    grid = t["grid"]
    if look == "sheet":
        # A worksheet as a program shows it: the letters of the columns and
        # the numbers of the rows are cells of the picture too.
        spare_rows, spare_cols = rng.randrange(0, 3), rng.randrange(0, 2)
        cols = len(grid[0]) + spare_cols
        inner = [row + [""] * spare_cols for row in grid] + [[""] * cols for _ in range(spare_rows)]
        grid = [[""] + [chr(65 + c) for c in range(cols)]] + [[str(r + 1)] + row for r, row in enumerate(inner)]
        t["merges"] = [[r + 1, c + 1, rs, cs] for r, c, rs, cs in t["merges"]]
        numeric = [False] + numeric + [False] * spare_cols
        t.update(grid=grid, header_rows=0, key_cols=None, kind="sheet", title=None, note=None)
        p.font, p.size = rng.choice(["Yu Gothic UI", "Meiryo UI", "MS PGothic", "Calibri"]), rng.choice([12, 13, 14])
        css = "table{border-collapse:collapse}td{border:1px solid #d4d4d4;padding:1px 6px;height:1.55em;white-space:nowrap;min-width:3.2em}td.n{text-align:right}td.k{background:#e9e9e9;color:#444;text-align:center;border:1px solid #b9b9b9;min-width:1.6em}td.b{font-weight:700}"
    hidden = covered(t)
    spans = {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
    out = []
    if t["title"]:
        out.append(f'<div class="cap"{p.t(t["title"], "caption")}>{E(t["title"])}</div>')
    out.append(f"<table{p.reg(t)}>")
    for r, row in enumerate(grid):
        out.append('<tr class="o">' if look == "striped" and r >= t["header_rows"] and (r - t["header_rows"]) % 2 == 0 else "<tr>")
        for c, text in enumerate(row):
            if (r, c) in hidden:
                continue
            rs, cs = spans.get((r, c), (1, 1))
            span = (f' rowspan="{rs}"' if rs > 1 else "") + (f' colspan="{cs}"' if cs > 1 else "")
            if look == "sheet":
                cls = "k" if r == 0 or c == 0 else ("n" if numeric[c] and r > 1 else "") + (" b" if r == 1 else "")
                tag = "td"
            else:
                head = r < t["header_rows"]
                label = t["kind"] == "form" and c % 2 == 0
                tag = "th" if head or label else "td"
                cls = "h" if head else "n" if numeric[c] and not label and cs == 1 else ""
            wrap = ' style="white-space:normal;max-width:17em"' if len(text) > 34 else ""
            place = p.t(text, "cell") if text else ""
            out.append(f'<{tag} class="{cls}"{span}{wrap}{place}>{E(text).replace(chr(10), "<br>") or "&nbsp;"}</{tag}>')
        out.append("</tr>")
    out.append("</table>")
    if t["note"]:
        out.append(f'<div class="note"{p.t(t["note"], "note")}>{E(t["note"])}</div>')
    p.css.append(css)
    p.body += out
    t["rules"] = look
    ruled = look in ("lightgrid", "darkhead", "sheet")
    p.truth = {"category": "table", "kind": ["table"] if ruled else ["table", "text"], "tables": [t], "features": {"rules": look, "table_kind": t["kind"]}}
    return name, p, "plain"


# -- screens ------------------------------------------------------------------


def web_screen(rng, name):
    title, fields = rng.choice(w.FORMS)
    keep = sorted(rng.sample(range(len(fields)), rng.randrange(3, len(fields) + 1)))
    fields = [fields[i] for i in keep]
    theme = rng.choice(["native", "native", "styled", "styled", "dark"])
    above = rng.random() < 0.35
    nav = rng.choice([None, None, "bar", "tabs"])
    ground, ink = ("#1f2023", "#e8e8e8") if theme == "dark" else (rng.choice(["#ffffff", "#ffffff", "#f5f6f8", "#fafafa"]), "#222222")
    p = Page(rng, rng.choice([520, 580, 640]), ground=ground, ink=ink, size=rng.choice([13, 14, 15, 16]), pad=0)
    accent = rng.choice(["#1a73e8", "#0b6e4f", "#6a1b9a", "#d84315", "#2f3e55"])
    css = f"#root{{width:{p.width}px}}.in{{padding:18px 24px 22px}}h2{{font-size:135%;margin:0 0 14px}}input,select,textarea,button{{font:inherit}}.row{{margin:0 0 12px;{'display:block' if above else 'display:flex;align-items:center'}}}"
    css += f".row>label{{{'display:block;margin:0 0 3px' if above else 'width:10.5em;flex:none'}}}.f{{width:{rng.choice([220, 260, 300])}px;box-sizing:border-box}}textarea.f{{resize:none}}.ck{{margin:0 0 8px}}.ck span,.rd span{{margin:0 14px 0 4px}}.btns{{margin:18px 0 0}}.btns button{{margin:0 10px 0 0}}"
    if theme == "styled":
        css += f".f{{border:1px solid #c4c9d0;border-radius:6px;padding:7px 10px;background:#fff}}button{{border-radius:6px;padding:8px 20px;border:1px solid #c4c9d0;background:#fff}}button.p{{background:{accent};color:#fff;border-color:{accent}}}input[type=checkbox],input[type=radio]{{accent-color:{accent}}}"
    elif theme == "dark":
        css += f":root{{color-scheme:dark}}.f{{border:1px solid #55585e;border-radius:4px;padding:6px 9px;background:#2b2d31;color:#e8e8e8}}button{{border-radius:4px;padding:7px 18px;border:1px solid #55585e;background:#2b2d31;color:#e8e8e8}}button.p{{background:{accent};border-color:{accent};color:#fff}}"
    else:
        css += "button{padding:4px 16px}"
    css += f".nav{{background:{accent if theme != 'dark' else '#111214'};color:#fff;padding:10px 24px}}.nav b{{margin-right:28px}}.nav span{{margin-right:22px;font-size:92%}}.tabs{{border-bottom:1px solid #c9c9c9;padding:10px 24px 0}}.tabs span{{display:inline-block;margin-right:24px;padding:0 2px 7px}}.tabs span.on{{border-bottom:3px solid {accent};font-weight:700}}"
    p.css.append(css)
    out, controls, marks, placeholder = [], [], [], False
    if nav:
        links = rng.choice(w.NAV)
        if nav == "bar":
            brand = rng.choice(w.FIRMS)
            out.append(f'<div class="nav"><b{p.t(brand, "nav")}>{E(brand)}</b>' + "".join(f'<span{p.t(x, "nav")}>{E(x)}</span>' for x in links) + "</div>")
        else:
            on = rng.randrange(len(links))
            out.append('<div class="tabs">' + "".join(f'<span class="{"on" if n == on else ""}"{p.t(x, "nav")}>{E(x)}</span>' for n, x in enumerate(links)) + "</div>")
    out.append(f'<div class="in"><h2{p.t(title, "title")}>{E(title)}</h2>')
    for label, kind, value, hint, _options in fields:
        item = {"kind": "select" if kind == "select" else "input", "label": label}
        shown = value if value and (not hint or rng.random() < 0.55) else None
        if kind == "select":
            control = f'<select class="f"{p.reg(item)}><option>{E(value)}</option></select>'
            shown = value
        elif kind == "textarea":
            control = f'<textarea class="f" rows="{rng.choice([2, 3])}" placeholder="{E(hint or "")}"{p.reg(item)}>{E(shown or "")}</textarea>'
        else:
            control = f'<input class="f" type="text" value="{E(shown or "")}" placeholder="{E(hint or "")}"{p.reg(item)}>'
        if shown:
            item["text"] = shown
            p.t(shown, "value", place=False)
        elif hint:
            # The grey words an empty field shows are the words in it.
            item["text"] = hint
            p.t(hint, "placeholder", place=False)
            placeholder = True
        controls.append(item)
        out.append(f'<div class="row"><label{p.t(label, "label")}>{E(label)}</label>{control}</div>')
    if rng.random() < 0.45:
        group, choices = rng.choice(w.FORM_RADIO)
        on = rng.randrange(len(choices))
        line = [f'<div class="row rd"><label{p.t(group, "label")}>{E(group)}</label><div>']
        for n, choice in enumerate(choices):
            mark = {"kind": "radio", "checked": n == on, "text": choice}
            marks.append(mark)
            line.append(f'<input type="radio" name="g"{" checked" if n == on else ""}{p.reg(mark)}><span{p.t(choice, "label")}>{E(choice)}</span>')
        out.append("".join(line) + "</div></div>")
    for text in rng.sample(w.FORM_CHECKS, rng.randrange(0, 3)):
        mark = {"kind": "checkbox", "checked": rng.random() < 0.5, "text": text}
        marks.append(mark)
        indent = "" if above else ' style="margin-left:10.5em"'
        out.append(f'<div class="ck"{indent}><input type="checkbox"{" checked" if mark["checked"] else ""}{p.reg(mark)}><span{p.t(text, "label")}>{E(text)}</span></div>')
    buttons = rng.choice(w.BUTTONS)
    line = ['<div class="btns"%s>' % ("" if above else ' style="margin-left:10.5em"')]
    for n, text in enumerate(buttons):
        item = {"kind": "button", "text": text}
        controls.append(item)
        p.t(text, "button", place=False)
        line.append(f'<button class="{"p" if n == 0 else ""}"{p.reg(item)}>{E(text)}</button>')
    out.append("".join(line) + "</div></div>")
    p.body += out
    p.truth = {"category": "screen", "kind": ["screen"], "controls": controls, "marks": marks, "features": {"labels": "above" if above else "left", "theme": theme, "nav": nav or "none", "placeholder": placeholder}}
    return name, p, "screen"


# -- text -------------------------------------------------------------------------


def web_text(rng, name, form):
    kinds = ["text"]
    if form == "article":
        p = Page(rng, rng.choice([480, 560, 660]))
        p.css.append(f"#root{{width:{p.width}px}}h1{{font-size:150%;margin:0 0 10px}}h2{{font-size:115%;margin:14px 0 6px}}p{{margin:0 0 10px;{'text-align:justify' if rng.random() < 0.3 else ''}}}ul{{margin:0 0 10px;padding-left:1.4em}}")
        pool = rng.sample(w.JP, 9) if rng.random() < 0.75 else rng.sample(w.EN, 9)
        if rng.random() < 0.7:
            title = rng.choice(w.TITLES)
            p.body.append(f'<h1{p.t(title, "title")}>{E(title)}</h1>')
        for head in rng.sample(w.HEADS, rng.randrange(1, 3)):
            p.body.append(f'<h2{p.t(head, "heading")}>{E(head)}</h2>')
            for _ in range(rng.randrange(1, 3)):
                text = join([pool.pop() for _ in range(rng.randrange(1, 3))])
                p.body.append(f'<p{p.t(text, "para")}>{E(text)}</p>')
        if rng.random() < 0.4:
            items = rng.sample(w.CHECKS[:12], 3)
            p.body.append("<ul>" + "".join(f'<li><span{p.t(x, "list")}>{E(x)}</span></li>' for x in items) + "</ul>")
    elif form == "code":
        dark = rng.random() < 0.65
        ground, ink = rng.choice([("#1e1e1e", "#d4d4d4"), ("#0d1117", "#c9d1d9"), ("#282c34", "#abb2bf")]) if dark else rng.choice([("#f6f8fa", "#24292f"), ("#ffffff", "#1f2328")])
        p = Page(rng, 900, ground=ground, ink=ink, size=rng.choice([13, 14, 15, 16]), font=rng.choice(["Consolas", "Cascadia Mono", "Courier New", "Lucida Console"]))
        p.css.append("pre{margin:0;font:inherit;line-height:1.5}")
        p.body.append("<pre>" + "".join(f'<div><span{p.t(line.strip(), "code")}>{E(line)}</span></div>' for line in rng.choice(w.CODE)) + "</pre>")
    elif form == "notice":
        kinds = ["text", "other"]
        p = Page(rng, rng.choice([460, 540, 620]))
        tones = {"info": ("#e7f3fe", "#2196f3"), "warn": ("#fff8e1", "#ffb300"), "error": ("#fdecea", "#e53935"), "ok": ("#e8f5e9", "#43a047")}
        boxed = rng.random() < 0.5
        p.css.append(f"#root{{width:{p.width}px}}.n{{margin:0 0 12px;padding:10px 14px;" + ("border-radius:6px;border:1px solid var(--c)" if boxed else "border-left:5px solid var(--c)") + "}.n b{display:block;margin:0 0 2px}")
        for head, text, tone in rng.sample(w.NOTICES, rng.randrange(1, 4)):
            ground, edge_ = tones[tone]
            p.body.append(f'<div class="n" style="background:{ground};--c:{edge_}"><b{p.t(head, "heading")}>{E(head)}</b><span{p.t(text, "para")}>{E(text)}</span></div>')
    elif form == "chat":
        kinds = ["text", "other"]
        p = Page(rng, rng.choice([420, 480, 560]), ground=rng.choice(["#ffffff", "#f4f5f7", "#e9eef5"]))
        mine, white = rng.choice([("#95ec69", False), ("#0b93f6", True), ("#d9fdd3", False), ("#5b5fc7", True)])
        p.css.append(f"#root{{width:{p.width}px}}.m{{margin:0 0 10px;display:flex;flex-direction:column;align-items:flex-start}}.m.r{{align-items:flex-end}}.who{{font-size:80%;color:#666;margin:0 6px 2px}}.b{{max-width:72%;padding:7px 12px;border-radius:14px;background:#ffffff;border:1px solid #e1e1e1}}.m.r .b{{background:{mine};border-color:{mine};color:{'#fff' if white else '#111'}}}")
        talk = rng.choice(w.CHATS)
        first = talk[0][0]
        for who, text in talk:
            side = "" if who == first else " r"
            p.body.append(f'<div class="m{side}"><div class="who"{p.t(who, "name")}>{E(who)}</div><div class="b"><span{p.t(text, "para")}>{E(text)}</span></div></div>')
    else:
        p = Page(rng, rng.choice([420, 500, 580]), ink=rng.choice(["#555555", "#666666", "#333333"]), size=rng.choice([10, 11, 12]))
        p.css.append(f"#root{{width:{p.width}px}}p{{margin:0 0 5px;line-height:1.45}}")
        for text in rng.sample(w.SMALL, rng.randrange(3, 6)):
            p.body.append(f'<p{p.t(text, "para")}>{E(text)}</p>')
    p.truth = {"category": "text", "kind": kinds, "features": {"form": form}}
    return name, p, "plain"


def web_emphasis(rng, name):
    p = Page(rng, rng.choice([400, 460, 540, 620]), size=rng.choice([14, 15, 16, 18]))
    p.css.append(f"#root{{width:{p.width}px}}h3{{font-size:120%;margin:0 0 10px}}p{{margin:0 0 12px}}.e{{white-space:nowrap}}mark{{color:inherit;padding:0 1px}}")
    colours = ["D32F2F", "1565C0", "2E7D32", "E65100", "6A1B9A", "AD1457"]
    grounds = ["FFF176", "FFE082", "B2EBF2", "C8E6C9", "F8BBD0", "FFD54F"]
    found = []
    if rng.random() < 0.6:
        head = rng.choice(w.HEADS)
        p.body.append(f'<h3{p.t(head, "heading")}>{E(head)}</h3>')
    for before, word, after in rng.sample(w.MARKED, rng.randrange(3, 7)):
        style = rng.choice(["color", "color", "highlight", "highlight", "strike", "underline", "plain", "bold"])
        lead = ""
        if rng.random() < 0.45:
            lead = rng.choice(w.EN if ord(before[0]) < 128 else w.JP) + (" " if ord(before[0]) < 128 else "")
        item = {"text": word}
        if style == "color":
            item["color"] = rng.choice(colours)
            inner = f'<span class="e" style="color:#{item["color"]}"{p.reg(item)}>{E(word)}</span>'
        elif style == "highlight":
            item["highlight"] = rng.choice(grounds)
            inner = f'<mark class="e" style="background:#{item["highlight"]}"{p.reg(item)}>{E(word)}</mark>'
        elif style == "strike":
            item["strike"] = True
            inner = f'<s class="e"{p.reg(item)}>{E(word)}</s>'
        elif style == "underline":
            item["underline"] = True
            offset = rng.choice(["", "", "text-underline-offset:0.2em", "text-underline-offset:0.3em;text-decoration-thickness:2px"])
            inner = f'<u class="e" style="{offset}"{p.reg(item)}>{E(word)}</u>'
        elif style == "bold":
            inner = f'<b class="e">{E(word)}</b>'
        else:
            inner = E(word)
        if style in ("color", "highlight", "strike", "underline"):
            found.append(item)
        whole = lead + before + word + after
        p.body.append(f'<p{p.t(whole, "para")}>{E(lead + before)}{inner}{E(after)}</p>')
    p.truth = {"category": "emphasis", "kind": ["text"], "emphasis": found, "features": {}}
    return name, p, "colour"


def web_marks(rng, name):
    style = rng.choice(["native", "native", "glyph", "glyph", "css"])
    p = Page(rng, rng.choice([440, 520, 600]), size=rng.choice([14, 15, 16, 18]))
    accent = rng.choice(["#1a73e8", "#107c41", "#d32f2f", "#5b5fc7", "#333333"])
    big = rng.choice([13, 16, 18, 20])
    css = f"h3{{font-size:120%;margin:0 0 10px}}.it{{margin:0 0 9px}}.gr{{margin:6px 0 9px}}.gr .q{{display:inline-block;min-width:7em}}.gr .c{{margin-right:18px;white-space:nowrap}}"
    css += f"input{{width:{big}px;height:{big}px;margin:0 6px 0 0;vertical-align:-0.15em;accent-color:{accent}}}"
    css += ".g{display:inline-block;line-height:1;margin-right:0.35em;font-family:'Segoe UI Symbol','Yu Gothic UI'}"
    css += f".x{{display:inline-block;box-sizing:border-box;width:1.1em;height:1.1em;border:1.5px solid #555;border-radius:3px;margin-right:0.45em;vertical-align:-0.2em;text-align:center;line-height:0.95em;font-size:95%;font-weight:700}}.x.on{{background:{accent};border-color:{accent};color:#fff}}.x.o{{border-radius:50%}}.x.o.on{{background:radial-gradient({accent} 0 42%,#fff 46%);border-color:{accent}}}"
    p.css.append(css)
    boxes = rng.choice([("☑", "☐"), ("■", "□"), ("☒", "☐")])
    rings = rng.choice([("●", "○"), ("◉", "○")])
    found = []

    def mark(kind, checked, text):
        item = {"kind": kind, "checked": checked, "text": text}
        found.append(item)
        if style == "native":
            return f'<input type="{kind}"{" checked" if checked else ""}{p.reg(item)}>'
        if style == "glyph":
            return f'<span class="g"{p.reg(item)}>{(boxes if kind == "checkbox" else rings)[0 if checked else 1]}</span>'
        tick = "✓" if checked and kind == "checkbox" else ""
        return f'<span class="x{" o" if kind == "radio" else ""}{" on" if checked else ""}"{p.reg(item)}>{tick}</span>'

    title = rng.choice(w.LIST_TITLES)
    p.body.append(f'<h3{p.t(title, "heading")}>{E(title)}</h3>')
    for text in rng.sample(w.CHECKS, rng.randrange(3, 7)):
        p.body.append(f'<div class="it">{mark("checkbox", rng.random() < 0.5, text)}<span{p.t(text, "para")}>{E(text)}</span></div>')
    for group, choices in rng.sample(w.CHOICES, rng.randrange(0, 3)):
        on = rng.randrange(len(choices))
        line = f'<div class="gr"><span class="q"{p.t(group, "label")}>{E(group)}</span>'
        for n, choice in enumerate(choices):
            line += f'<span class="c">{mark("radio", n == on, choice)}<span{p.t(choice, "para")}>{E(choice)}</span></span>'
        p.body.append(line + "</div>")
    p.truth = {"category": "marks", "kind": ["text"], "marks": found, "features": {"form": style}}
    return name, p, "plain"


# ---------------------------------------------------------------------------
# Charts drawn by matplotlib
# ---------------------------------------------------------------------------

MPL_FONTS = ["meiryo.ttc", "YuGothM.ttc", "BIZ-UDGothicR.ttc", "msgothic.ttc"]
MPL_STYLES = ["default", "default", "default", "ggplot", "seaborn-v0_8-whitegrid", "bmh", "seaborn-v0_8-ticks"]
PALETTES = [
    ["#1f77b4", "#ff7f0e", "#2ca02c", "#d62728", "#9467bd", "#8c564b"], ["#66c2a5", "#fc8d62", "#8da0cb", "#e78ac3", "#a6d854"],
    ["#1b9e77", "#d95f02", "#7570b3", "#e7298a", "#e6ab02"], ["#003f5c", "#bc5090", "#ffa600", "#58508d", "#ff6361"], ["#264653", "#2a9d8f", "#e9c46a", "#f4a261", "#e76f51"],
]
_mpl_fonts = {}


def mpl_font(file):
    from matplotlib import font_manager

    if file not in _mpl_fonts:
        font_manager.fontManager.addfont(FONT_DIR + file)
        _mpl_fonts[file] = font_manager.FontProperties(fname=FONT_DIR + file).get_name()
    return _mpl_fonts[file]


def apart(colours):
    """Whether each colour differs clearly from every other."""
    values = [rgb(c.lstrip("#")) for c in colours]
    return all(max(abs(a - b) for a, b in zip(values[i], values[j])) > 60 for i in range(len(values)) for j in range(i))


def mpl_texts(fig, ax, extra=()):
    """The texts the figure shows, with their places in its picture."""
    renderer = fig.canvas.get_renderer()
    height = fig.canvas.get_width_height()[1]
    out = []

    def add(artist, role):
        text = artist.get_text().strip()
        if text and artist.get_visible():
            b = artist.get_window_extent(renderer)
            out.append({"text": text, "role": role, "box": [round(b.x0), round(height - b.y1), round(b.width), round(b.height)]})

    add(ax.title, "title")
    add(ax.xaxis.label, "axis_title")
    add(ax.yaxis.label, "axis_title")
    for axis, (low, high) in ((ax.xaxis, sorted(ax.get_xlim())), (ax.yaxis, sorted(ax.get_ylim()))):
        for tick in axis.get_major_ticks():
            if low - 1e-9 <= tick.get_loc() <= high + 1e-9:
                add(tick.label1, "axis")
    legend = ax.get_legend()
    if legend:
        for text in legend.get_texts():
            add(text, "legend")
    for text in list(ax.texts) + list(extra):
        add(text, "label")
    return out


def mpl_image(fig):
    fig.canvas.draw()
    return Image.fromarray(np.asarray(fig.canvas.buffer_rgba())).convert("RGB")


def mpl_chart(rng, name, folder, form):
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    from matplotlib import colors as mcolors
    from matplotlib.ticker import FuncFormatter

    cats = rng.choice(w.CHART_CATS)
    cats = cats[: rng.randrange(3, len(cats) + 1)]
    count = {"bar": 1, "grouped": rng.randrange(2, 4), "stacked": rng.randrange(2, 4), "hbar": rng.randrange(1, 3), "line": rng.randrange(1, 4), "combo": rng.randrange(2, 4)}[form]
    names = rng.choice([s for s in w.CHART_SERIES if len(s) >= count])[:count]
    kinds = ["line"] * count if form == "line" else ["bar"] * (count - 1) + ["line"] if form == "combo" else ["bar"] * count
    while True:
        colours = rng.sample(rng.choice(PALETTES), count)
        if apart(colours):
            break
    scale = rng.choice([1, 10, 100, 1000])
    base = rng.choice([0, 0, 3, 8]) * scale * 10 if form == "line" else 0
    values = [[base + rng.randrange(2, 100) * scale for _ in cats] for _ in range(count)]
    if scale == 1 and rng.random() < 0.4:
        values = [[v + rng.randrange(0, 10) / 10 for v in row] for row in values]
    style = rng.choice(MPL_STYLES)
    with plt.style.context(style):
        plt.rcParams.update({"font.family": mpl_font(rng.choice(MPL_FONTS)), "axes.unicode_minus": False, "font.size": rng.choice([9, 10, 11, 12])})
        fig, ax = plt.subplots(figsize=rng.choice([(6.4, 4.0), (7.0, 4.2), (5.6, 3.8), (8.0, 4.5)]), dpi=rng.choice([90, 100, 120, 144]))
        x = np.arange(len(cats))
        edge_ = {"edgecolor": "black", "linewidth": 0.8} if rng.random() < 0.3 else {}
        bars = [s for s in range(count) if kinds[s] == "bar"]
        containers, lines = {}, {}
        horizontal = form == "hbar"
        labelled = form in ("bar", "grouped", "hbar") and rng.random() < 0.35
        bottom = np.zeros(len(cats))
        for n, s in enumerate(bars):
            if form == "stacked":
                containers[s] = ax.bar(x, values[s], 0.62, bottom=bottom, color=colours[s], label=names[s], **edge_)
                bottom = bottom + np.array(values[s])
            else:
                width = (0.8 if len(bars) > 1 else rng.choice([0.5, 0.62, 0.75])) / len(bars)
                at = x + (n - (len(bars) - 1) / 2) * width
                draw = ax.barh if horizontal else ax.bar
                containers[s] = draw(at, values[s], width, color=colours[s], label=names[s], **edge_)
            if labelled:
                ax.bar_label(containers[s], padding=2, fontsize=plt.rcParams["font.size"] - 1)
        marker = rng.choice(["o", "s", "^", "D", None])
        for s in range(count):
            if kinds[s] == "line":
                lines[s] = ax.plot(x, values[s], color=colours[s], label=names[s], marker=marker, linewidth=rng.choice([1.5, 2, 2.5]), linestyle="--" if s == 2 and rng.random() < 0.5 else "-")[0]
        rotated = not horizontal and max(len(c) for c in cats) >= 4 and rng.random() < 0.4
        if horizontal:
            ax.set_yticks(x, cats)
            top_first = rng.random() < 0.5
            if top_first:
                ax.invert_yaxis()
        else:
            ax.set_xticks(x, cats, rotation=rng.choice([30, 45]) if rotated else 0, ha="right" if rotated else "center")
        value_axis = ax.xaxis if horizontal else ax.yaxis
        if scale >= 100 and rng.random() < 0.6:
            value_axis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:,.0f}"))
        if rng.random() < 0.75:
            ax.set_title(rng.choice(w.CHART_TITLES))
        unit = rng.random() < 0.4
        if unit:
            (ax.set_xlabel if horizontal else ax.set_ylabel)(rng.choice(w.CHART_UNITS))
        if style == "default" and rng.random() < 0.6:
            ax.grid(axis="x" if horizontal else "y", linestyle=rng.choice(["--", ":", "-"]), alpha=0.6)
            ax.set_axisbelow(True)
        legend = count > 1 or rng.random() < 0.3
        if legend:
            ax.legend(frameon=rng.random() < 0.8)
        fig.tight_layout()
        image = mpl_image(fig)
        low, high = sorted((ax.get_xlim() if horizontal else ax.get_ylim()))
        series = []
        for s in range(count):
            colour = containers[s].patches[0].get_facecolor() if kinds[s] == "bar" else lines[s].get_color()
            item = {"type": kinds[s], "color": mcolors.to_hex(colour)[1:].upper(), "values": list(values[s])}
            if legend:
                item["name"] = names[s]
            series.append(item)
        order = list(cats)
        if horizontal and not top_first:
            # Bars drawn upward from the axis: the first is the lowest.
            order = order[::-1]
            for item in series:
                item["values"] = item["values"][::-1]
        texts = mpl_texts(fig, ax)
        plt.close(fig)
    chart = {"type": "combo" if form == "combo" else "line" if form == "line" else "bar", "categories": order, "series": series, "axis": [round(float(low), 6), round(float(high), 6)]}
    if horizontal:
        chart["horizontal"] = True
    if form == "stacked":
        chart["stacked"] = True
    features = {"form": form, "series": count, "legend": legend, "maker": "mpl", "style": style, "rotated": bool(rotated), "axis_title": unit, "data_labels": labelled, "from_zero": bool(abs(low) < 1e-9)}
    finish(folder, name, image, {"category": "chart", "kind": ["chart"], "chart": chart, "texts": texts, "features": features}, "colour")


def mpl_graphic(rng, name, folder, form):
    """Graphs whose values the contract says are not read: no chart is
    recorded for them."""
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    cats = rng.choice(w.CHART_CATS)
    cats = cats[: rng.randrange(3, min(6, len(cats)) + 1)]
    colours = rng.choice(PALETTES)
    extra = []
    with plt.style.context("default"):
        plt.rcParams.update({"font.family": mpl_font(rng.choice(MPL_FONTS)), "axes.unicode_minus": False, "font.size": rng.choice([9, 10, 11])})
        polar = {"projection": "polar"} if form == "radar" else {}
        fig, ax = plt.subplots(figsize=rng.choice([(6.0, 4.0), (5.2, 4.2), (6.6, 4.4)]), dpi=rng.choice([100, 120]), subplot_kw=polar)
        if form == "pie":
            values = [rng.randrange(5, 60) for _ in cats]
            _, labels, percents = ax.pie(values, labels=cats, autopct="%1.1f%%", colors=colours[: len(cats)], startangle=90, counterclock=False)
            extra = list(labels) + list(percents)
        elif form == "scatter":
            n = rng.randrange(25, 70)
            xs = [rng.uniform(0, 100) for _ in range(n)]
            ax.scatter(xs, [v * rng.uniform(0.4, 1.3) + rng.uniform(-12, 12) for v in xs], color=colours[0], s=rng.choice([14, 22, 30]))
            ax.set_xlabel(rng.choice(["在院日数（日）", "Latency (ms)", "専有面積（㎡）"]))
            ax.grid(alpha=0.4)
        elif form == "area":
            names = rng.choice([s for s in w.CHART_SERIES if len(s) >= 2])[:2]
            x = np.arange(len(cats))
            ax.stackplot(x, [[rng.randrange(10, 90) for _ in cats] for _ in names], labels=names, colors=colours[:2], alpha=0.85)
            ax.set_xticks(x, cats)
            ax.legend(loc="upper left")
        elif form == "radar":
            angles = np.linspace(0, 2 * np.pi, len(cats), endpoint=False).tolist()
            values = [rng.randrange(30, 100) for _ in cats]
            ax.plot(angles + angles[:1], values + values[:1], color=colours[0])
            ax.fill(angles + angles[:1], values + values[:1], color=colours[0], alpha=0.25)
            ax.set_xticks(angles, cats)
        else:
            x = np.arange(len(cats))
            values = [rng.randrange(-80, 90) for _ in cats]
            values[rng.randrange(len(values))] = -rng.randrange(20, 80)
            ax.bar(x, values, 0.62, color=colours[0])
            ax.axhline(0, color="black", linewidth=0.8)
            ax.set_xticks(x, cats)
        if form != "radar" or rng.random() < 0.5:
            ax.set_title(rng.choice(w.CHART_TITLES))
        fig.tight_layout()
        image = mpl_image(fig)
        texts = mpl_texts(fig, ax, extra)
        seen, unique = set(), []
        for item in texts:
            key = (item["text"], tuple(item["box"]))
            if key not in seen:
                seen.add(key)
                unique.append(item)
        plt.close(fig)
    kinds = ["other", "chart"] if form in ("area", "negative") else ["other"]
    finish(folder, name, image, {"category": "graphic", "kind": kinds, "texts": unique, "features": {"form": form, "maker": "mpl"}}, "colour")


# ---------------------------------------------------------------------------
# Charts of Excel
# ---------------------------------------------------------------------------

EXCEL_PS = r"""
param([string]$JobFile, [string]$Out)
$ErrorActionPreference = 'Stop'
$jobs = Get-Content -LiteralPath $JobFile -Encoding UTF8 -Raw | ConvertFrom-Json
$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
$results = @()
function Hex([int]$bgr) { '{0:X2}{1:X2}{2:X2}' -f ($bgr -band 255), (($bgr -shr 8) -band 255), (($bgr -shr 16) -band 255) }
try {
    foreach ($job in $jobs) {
        $book = $excel.Workbooks.Add()
        try {
            $sheet = $book.Worksheets.Item(1)
            $sheet.Columns.Item(1).NumberFormat = '@'
            $sheet.Rows.Item(1).NumberFormat = '@'
            $n = $job.cats.Count
            $k = $job.series.Count
            for ($i = 0; $i -lt $n; $i++) { $sheet.Cells.Item($i + 2, 1).Value2 = [string]$job.cats[$i] }
            for ($s = 0; $s -lt $k; $s++) {
                $sheet.Cells.Item(1, $s + 2).Value2 = [string]$job.series[$s].name
                for ($i = 0; $i -lt $n; $i++) { $sheet.Cells.Item($i + 2, $s + 2).Value2 = [double]$job.series[$s].values[$i] }
            }
            $range = $sheet.Range($sheet.Cells.Item(1, 1), $sheet.Cells.Item($n + 1, $k + 1))
            $shape = $sheet.Shapes.AddChart2(-1, [int]$job.type, 20, 20, [double]$job.w, [double]$job.h)
            $chart = $shape.Chart
            $chart.SetSourceData($range, 2)
            if ([int]$job.color -gt 0) { $chart.ChartColor = [int]$job.color }
            for ($s = 0; $s -lt $k; $s++) {
                if ([string]$job.series[$s].type -eq 'line' -and [int]$job.type -ne 4 -and [int]$job.type -ne 65) { $chart.SeriesCollection($s + 1).ChartType = [int]$job.line }
            }
            if ([string]$job.title) { $chart.HasTitle = $true; $chart.ChartTitle.Text = [string]$job.title } else { $chart.HasTitle = $false }
            if ([int]$job.legend -ne 0) { $chart.HasLegend = $true; $chart.Legend.Position = [int]$job.legend } else { $chart.HasLegend = $false }
            $chart.ChartArea.Font.Name = [string]$job.font
            $axis = $chart.Axes(2)
            $axis.TickLabels.NumberFormat = '#,##0'
            if ($job.labels) { $chart.SeriesCollection(1).HasDataLabels = $true }
            $chart.Refresh()
            $colours = @()
            for ($s = 0; $s -lt $k; $s++) {
                $ser = $chart.SeriesCollection($s + 1)
                if ([string]$job.series[$s].type -eq 'line') { $colours += (Hex ([int]$ser.Format.Line.ForeColor.RGB)) } else { $colours += (Hex ([int]$ser.Format.Fill.ForeColor.RGB)) }
            }
            $chart.Export([string]$job.png, 'PNG') | Out-Null
            $results += [pscustomobject]@{ name = [string]$job.name; min = [double]$axis.MinimumScale; max = [double]$axis.MaximumScale; unit = [double]$axis.MajorUnit; colours = $colours }
        } catch { Write-Output "FAILED $($job.name) $_" }
        $book.Close($false)
    }
} finally {
    $excel.Quit()
    [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}
ConvertTo-Json -InputObject $results -Depth 5 | Set-Content -LiteralPath $Out -Encoding UTF8
"""
EXCEL_TYPES = {"column": 51, "bar": 57, "stacked": 52, "line": 4, "combo": 51}


def excel_job(rng, name, form, build):
    cats = rng.choice(w.CHART_CATS)
    cats = cats[: rng.randrange(3, len(cats) + 1)]
    count = {"column": rng.randrange(1, 4), "bar": rng.randrange(1, 3), "stacked": rng.randrange(2, 4), "line": rng.randrange(1, 4), "combo": rng.randrange(2, 4)}[form]
    names = rng.choice([s for s in w.CHART_SERIES if len(s) >= count])[:count]
    kinds = ["line"] * count if form == "line" else ["bar"] * (count - 1) + ["line"] if form == "combo" else ["bar"] * count
    scale = rng.choice([1, 10, 100])
    series = [{"name": names[s], "type": kinds[s], "values": [rng.randrange(12, 100) * scale for _ in cats]} for s in range(count)]
    markers = rng.random() < 0.6
    return {
        "name": name, "form": form, "type": 65 if form == "line" and markers else EXCEL_TYPES[form], "line": 65 if markers else 4, "cats": cats, "series": series,
        "title": rng.choice(w.CHART_TITLES) if count == 1 or rng.random() < 0.75 else "", "legend": rng.choice([-4107, -4107, -4152, -4160]) if count > 1 or rng.random() < 0.3 else 0,
        "color": rng.choice([0, 0, 10, 11, 12, 13]), "font": rng.choice(["Meiryo UI", "Yu Gothic UI", "BIZ UDPGothic", "游ゴシック"]), "labels": form in ("column", "bar") and count == 1 and rng.random() < 0.4,
        "w": rng.choice([420, 480, 540]), "h": rng.choice([260, 300, 320]), "png": str(build / f"{name}.png"),
    }


def run_excel(folder, jobs):
    build = folder / "build" / "excel"
    script, listing, answer = build / "charts.ps1", build / "jobs.json", build / "results.json"
    script.write_text(EXCEL_PS, encoding="utf-8-sig")
    listing.write_text(json.dumps(jobs, ensure_ascii=False), encoding="utf-8")
    answer.unlink(missing_ok=True)
    done = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(script), "-JobFile", str(listing), "-Out", str(answer)], capture_output=True, text=True)
    if done.stdout.strip() or done.stderr.strip():
        print(done.stdout[-2000:], done.stderr[-2000:])
    results = json.loads(answer.read_text(encoding="utf-8-sig")) if answer.exists() else []
    if isinstance(results, dict):
        results = [results]
    by_name = {r["name"]: r for r in results}
    made = 0
    for job in jobs:
        result, picture = by_name.get(job["name"]), Path(job["png"])
        if result is None or not picture.exists():
            print("not made:", job["name"])
            continue
        image = Image.open(picture).convert("RGB")
        colours = result["colours"] if isinstance(result["colours"], list) else [result["colours"]]
        pixels = np.asarray(image).reshape(-1, 3).astype(int)
        for colour in colours:
            if (np.abs(pixels - np.array(rgb(colour))).max(axis=1) <= 6).sum() < 40:
                print("colour not seen in the picture:", job["name"], colour)
        legend = job["legend"] != 0
        series = []
        for item, colour in zip(job["series"], colours):
            record = {"type": item["type"], "color": colour, "values": list(item["values"])}
            if legend:
                record["name"] = item["name"]
            series.append(record)
        cats = list(job["cats"])
        if job["form"] == "bar":
            # Excel sets the first category of a bar chart at the foot.
            cats = cats[::-1]
            for record in series:
                record["values"] = record["values"][::-1]
        low, high, unit = result["min"], result["max"], result["unit"]
        ticks, v = [], low
        while v <= high + unit / 2:
            ticks.append(f"{round(v):,}")
            v += unit
        texts = ([{"text": job["title"], "role": "title"}] if job["title"] else []) + [{"text": c, "role": "category"} for c in cats] + [{"text": t, "role": "axis"} for t in ticks]
        if legend:
            texts += [{"text": item["name"], "role": "legend"} for item in job["series"]]
        if job["labels"]:
            texts += [{"text": f"{value:,}", "role": "label"} for value in job["series"][0]["values"]]
        chart = {"type": "combo" if job["form"] == "combo" else "line" if job["form"] == "line" else "bar", "categories": cats, "series": series, "axis": [low, high]}
        if job["form"] == "bar":
            chart["horizontal"] = True
        if job["form"] == "stacked":
            chart["stacked"] = True
        features = {"form": job["form"], "series": len(series), "legend": legend, "maker": "excel", "data_labels": bool(job["labels"]), "from_zero": abs(low) < 1e-9}
        finish(folder, job["name"], image, {"category": "chart", "kind": ["chart"], "chart": chart, "texts": texts, "features": features, "font": job["font"]}, "colour")
        made += 1
    return made


# ---------------------------------------------------------------------------
# Diagrams of PowerPoint
# ---------------------------------------------------------------------------

PASTEL = ["FBE5D6", "DAE3F3", "E2F0D9", "FFE699", "EDEDED", "E4DFEC", "D5F0EE", "F9D5DC"]
SOLID = ["4472C4", "ED7D31", "70AD47", "5B9BD5", "7030A0", "C00000", "00897B", "37474F"]
INKS = ["000000", "1F3864", "404040", "7F6000"]


def node(geometry, cx, cy, width, height, text, **more):
    return {"geometry": geometry, "box": [cx - width / 2, cy - height / 2, cx + width / 2, cy + height / 2], "text": text, **more}


def centre(s):
    x0, y0, x1, y1 = s["box"]
    return (x0 + x1) / 2, (y0 + y1) / 2


def side(s, where):
    """The middle of a side of a shape, on its outline."""
    x0, y0, x1, y1 = s["box"]
    cx, cy = centre(s)
    width, height = x1 - x0, y1 - y0
    inset = 0.0
    if s["geometry"] == "parallelogram":
        inset = min(width, height) * 0.25 / 2
    elif s["geometry"] == "triangle":
        inset = width / 4
    return {"left": (x0 + inset, cy), "right": (x1 - inset, cy), "top": (cx, y0), "bottom": (cx, y1)}[where]


def toward(s, point):
    """Where the line from the middle of a shape to `point` leaves it."""
    cx, cy = centre(s)
    a, b = (s["box"][2] - s["box"][0]) / 2, (s["box"][3] - s["box"][1]) / 2
    dx, dy = point[0] - cx, point[1] - cy
    if s["geometry"] == "ellipse":
        k = 1 / math.sqrt((dx / a) ** 2 + (dy / b) ** 2)
    elif s["geometry"] == "diamond":
        k = 1 / (abs(dx) / a + abs(dy) / b)
    else:
        k = min(a / abs(dx) if dx else 1e9, b / abs(dy) if dy else 1e9)
    return cx + dx * k, cy + dy * k


def styler(rng):
    """How the shapes of one diagram are filled and outlined."""
    look = rng.choice(["outline", "pastel", "pastel", "solid", "solid", "pastel-noline"])
    ink = rng.choice(INKS)

    def style():
        if look == "outline":
            return {"line": ink}
        if look == "pastel":
            return {"fill": rng.choice(PASTEL), "line": ink}
        if look == "pastel-noline":
            return {"fill": rng.choice(PASTEL), "outline": False}
        fill = rng.choice(SOLID)
        return {"fill": fill, "outline": False, "ink": "FFFFFF"}

    return look, style


def words(rng, count):
    pool = rng.choice([names for names in w.FLOWS.values() if len(names) >= count])
    return rng.sample(pool, count)


def d_cycle(rng):
    look, style = styler(rng)
    count = rng.randrange(4, 7)
    names = words(rng, count)
    width, height = rng.choice([130, 150]), rng.choice([54, 62])
    rx, ry = rng.choice([200, 230]), rng.choice([150, 170])
    cx, cy = 30 + width / 2 + rx, 30 + height / 2 + ry
    shapes = [node(rng.choice(["rect", "roundRect", "ellipse"]), cx + rx * math.sin(2 * math.pi * n / count), cy - ry * math.cos(2 * math.pi * n / count), width, height, names[n], **style()) for n in range(count)]
    arrow = rng.choice(["to", "to", "to", "both"])
    connectors = []
    for a, b in zip(shapes, shapes[1:] + shapes[:1]):
        connectors.append({"points": [toward(a, centre(b)), toward(b, centre(a))], "arrow": arrow, "from": a["text"], "to": b["text"]})
    return {"template": "cycle", "look": look, "size": (2 * cx, 2 * cy), "shapes": shapes, "connectors": connectors}


def d_swimlane(rng):
    look, style = styler(rng)
    lanes = rng.choice(w.LANES)
    lanes = lanes[: rng.randrange(2, len(lanes) + 1)]
    count = rng.randrange(4, 7)
    names = words(rng, count)
    width, height, gap = rng.choice([118, 132]), rng.choice([50, 58]), rng.choice([46, 60])
    lane_h = height + 74
    frame_w = 30 + count * (width + gap) - gap + 30
    frame_fill = rng.choice([None, None, "F7F7F7", "F3F8FC"])
    shapes, connectors, steps = [], [], []
    for n, lane in enumerate(lanes):
        frame = {"geometry": "rect", "box": [20, 20 + n * lane_h, 20 + frame_w, 20 + (n + 1) * lane_h], "text": lane, "frame": True, "line": "8C8C8C"}
        if frame_fill:
            frame["fill"] = frame_fill
        shapes.append(frame)
    at = rng.randrange(len(lanes))
    decided = False
    for n in range(count):
        if n and rng.random() < 0.55:
            at = rng.choice([k for k in range(len(lanes)) if k != at])
        if n == 0 or n == count - 1:
            geometry = rng.choice(["roundRect", "ellipse"])
        elif not decided and len(names[n]) <= 5 and "\n" not in names[n] and rng.random() < 0.4:
            geometry, decided = "diamond", True
        else:
            geometry = rng.choice(["rect", "rect", "rect", "parallelogram", "hexagon"])
        step = node(geometry, 20 + 30 + n * (width + gap) + width / 2, 20 + at * lane_h + 34 + (lane_h - 34) / 2 - 4, width + (20 if geometry == "diamond" else 0), height + (24 if geometry == "diamond" else 0), names[n], inside=lanes[at], **(style() if geometry != "diamond" else {"line": "404040"}))
        steps.append(step)
    shapes += steps
    label = rng.sample(w.LINK_WORDS, 2)
    for a, b in zip(steps, steps[1:]):
        (ax_, ay), (bx, by) = side(a, "right"), side(b, "left")
        if abs(ay - by) < 1:
            line = {"points": [(ax_, ay), (bx, by)]}
        else:
            mx = (a["box"][2] + b["box"][0]) / 2
            line = {"points": [(ax_, ay), (mx, ay), (mx, by), (bx, by)]}
        line.update(arrow="to", **{"from": a["text"], "to": b["text"]})
        if a["geometry"] == "diamond" and abs(ay - by) < 1:
            line.update(text=label.pop(), text_at=((ax_ + bx) / 2, ay - 22))
        connectors.append(line)
    return {"template": "swimlane", "look": look, "size": (20 + frame_w + 20, 20 + len(lanes) * lane_h + 20), "shapes": shapes, "connectors": connectors}


def d_grid(rng):
    look, style = styler(rng)
    cols = rng.randrange(3, 5)
    names = words(rng, 2 * cols)
    width, height, gap_x, gap_y = rng.choice([124, 140]), rng.choice([52, 60]), rng.choice([50, 64]), rng.choice([56, 70])
    left = 60
    rows = []
    for r in range(2):
        row = []
        for c in range(cols):
            geometry = rng.choice(["rect", "rect", "roundRect", "hexagon", "can", "triangle"]) if r == 1 else rng.choice(["rect", "rect", "roundRect", "hexagon"])
            tall = height + (24 if geometry in ("can", "triangle") else 0)
            row.append(node(geometry, left + width / 2 + c * (width + gap_x), 40 + height / 2 + r * (height + 24 + gap_y) + (12 if r == 1 else 0), width, tall if r == 1 else height, names[r * cols + c], **style()))
        rows.append(row)
    connectors = []
    for a, b in zip(rows[0], rows[0][1:]):
        connectors.append({"points": [side(a, "right"), side(b, "left")], "arrow": "to", "from": a["text"], "to": b["text"]})
    a, b = rows[0][-1], rows[1][-1]
    connectors.append({"points": [side(a, "bottom"), side(b, "top")], "arrow": "to", "from": a["text"], "to": b["text"]})
    for a, b in zip(rows[1][::-1], rows[1][::-1][1:]):
        connectors.append({"points": [side(a, "left"), side(b, "right")], "arrow": "to", "from": a["text"], "to": b["text"]})
    if rng.random() < 0.55:
        a, b = rows[1][0], rows[0][0]
        (ax_, ay), (bx, by) = side(a, "left"), side(b, "left")
        out = left - 34
        line = {"points": [(ax_, ay), (out, ay), (out, by), (bx, by)], "arrow": "to", "from": a["text"], "to": b["text"]}
        if rng.random() < 0.5:
            line["dash"] = True
        connectors.append(line)
    return {"template": "grid", "look": look, "size": (left + cols * (width + gap_x) - gap_x + 40, rows[1][0]["box"][3] + 54), "shapes": [s for row in rows for s in row], "connectors": connectors}


def d_fan(rng):
    look, style = styler(rng)
    ins, outs = rng.randrange(2, 5), rng.randrange(2, 5)
    names = words(rng, ins + outs + 1)
    width, height, step = rng.choice([128, 146]), rng.choice([48, 56]), rng.choice([78, 90])
    gap = rng.choice([110, 140])
    tall = max(ins, outs) * step
    x1, x2, x3 = 30 + width / 2, 30 + width + gap + width / 2, 30 + 2 * (width + gap) + width / 2
    sources = [node(rng.choice(["rect", "roundRect"]), x1, 30 + tall / 2 + (n - (ins - 1) / 2) * step, width, height, names.pop(), **style()) for n in range(ins)]
    hub = node(rng.choice(["ellipse", "diamond", "rect"]), x2, 30 + tall / 2, width + 10, height + 26, names.pop(), **style())
    targets = [node(rng.choice(["rect", "roundRect", "ellipse"]), x3, 30 + tall / 2 + (n - (outs - 1) / 2) * step, width, height, names.pop(), **style()) for n in range(outs)]
    arrow = rng.choice(["to", "to", "to", "none"])
    connectors = []
    for s in sources:
        p = side(s, "right")
        connectors.append({"points": [p, toward(hub, p)], "arrow": arrow, "from": s["text"], "to": hub["text"]})
    for t in targets:
        p = toward(t, centre(hub)) if t["geometry"] == "ellipse" else side(t, "left")
        connectors.append({"points": [toward(hub, p), p], "arrow": arrow, "from": hub["text"], "to": t["text"]})
    return {"template": "fan", "look": look, "size": (x3 + width / 2 + 30, 30 + tall + 30), "shapes": sources + [hub] + targets, "connectors": connectors}


def d_layers(rng):
    look, style = styler(rng)
    titles = rng.choice(w.LAYERS)
    titles = titles[: rng.randrange(3, len(titles) + 1)]
    width, height, gap = rng.choice([118, 134]), rng.choice([46, 54]), rng.choice([34, 46])
    most = rng.randrange(3, 5)
    names = words(rng, min(9, most * len(titles)))
    label_w = max(sum(19 if ord(ch) > 255 else 11 for ch in title) for title in titles) + 40
    frame_w = label_w + most * (width + gap) + 10
    frame_h, frame_gap = height + 44, rng.choice([26, 36])
    frame_fill = rng.choice([None, "F7F7F7", "FAFAF5"])
    shapes, rows = [], []
    for n, title in enumerate(titles):
        top = 20 + n * (frame_h + frame_gap)
        frame = {"geometry": "rect", "box": [20, top, 20 + frame_w, top + frame_h], "text": title, "frame": "side", "line": "8C8C8C"}
        if frame_fill:
            frame["fill"] = frame_fill
        shapes.append(frame)
        # Every frame holds a box: those after this one are left one each.
        count = max(1, min(len(names) - (len(titles) - 1 - n), rng.randrange(2, most + 1)))
        places = sorted(rng.sample(range(most), count))
        row = [node(rng.choice(["rect", "rect", "roundRect", "can"] if n == len(titles) - 1 else ["rect", "rect", "roundRect"]), 20 + label_w + c * (width + gap) + width / 2, top + frame_h / 2, width, height, names.pop(), inside=title, **style()) for c in places]
        rows.append(row)
        shapes += row
    connectors = []
    for upper, lower in zip(rows, rows[1:]):
        if not upper or not lower:
            continue
        pairs = set()
        for _ in range(rng.randrange(1, 3)):
            pairs.add((rng.randrange(len(upper)), rng.randrange(len(lower))))
        for i, j in sorted(pairs):
            a, b = upper[i], lower[j]
            connectors.append({"points": [side(a, "bottom"), side(b, "top")], "arrow": rng.choice(["to", "to", "both"]), "from": a["text"], "to": b["text"]})
    return {"template": "layers", "look": look, "size": (20 + frame_w + 20, 20 + len(titles) * (frame_h + frame_gap) - frame_gap + 20), "shapes": shapes, "connectors": connectors}


DIAGRAMS = {"cycle": d_cycle, "swimlane": d_swimlane, "grid": d_grid, "fan": d_fan, "layers": d_layers}
PPT_FONTS = [("Meiryo UI", "Meiryo UI"), ("Yu Gothic", "游ゴシック"), ("Calibri", "游ゴシック"), ("BIZ UDPGothic", "BIZ UDPゴシック"), ("Segoe UI", "Yu Gothic UI"), ("Arial", "ＭＳ Ｐゴシック")]
PPT_PS = r"""
param([string]$List)
$ErrorActionPreference = 'Stop'
$jobs = Get-Content -LiteralPath $List -Encoding UTF8 | ForEach-Object { ,($_ -split "`t") }
# A PowerPoint that was open before is someone's work: it is left open.
$mine = -not (Get-Process -Name POWERPNT -ErrorAction SilentlyContinue)
$app = New-Object -ComObject PowerPoint.Application
try {
    foreach ($job in $jobs) {
        [string]$source = $job[0]; [string]$target = $job[1]; [int]$w = $job[2]; [int]$h = $job[3]
        try {
            $deck = $app.Presentations.Open($source, -1, 0, 0)
            $deck.Slides.Item(1).Export($target, 'PNG', $w, $h)
            $deck.Close()
        } catch { Write-Output "FAILED $source $_" }
    }
} finally {
    if ($mine) { $app.Quit() }
    [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($app)
}
"""


def ppt_deck(spec, path, rng):
    """The diagram as a slide of its own size, a unit of the diagram a pixel at 96 dpi."""
    from pptx import Presentation
    from pptx.dml.color import RGBColor
    from pptx.enum.dml import MSO_LINE
    from pptx.enum.shapes import MSO_CONNECTOR, MSO_SHAPE
    from pptx.enum.text import MSO_ANCHOR, PP_ALIGN
    from pptx.oxml.ns import qn
    from pptx.util import Emu, Pt

    def emu(v):
        return Emu(round(v * 9525))

    kinds = {"rect": MSO_SHAPE.RECTANGLE, "roundRect": MSO_SHAPE.ROUNDED_RECTANGLE, "ellipse": MSO_SHAPE.OVAL, "diamond": MSO_SHAPE.DIAMOND, "triangle": MSO_SHAPE.ISOSCELES_TRIANGLE, "parallelogram": MSO_SHAPE.PARALLELOGRAM, "hexagon": MSO_SHAPE.HEXAGON, "can": MSO_SHAPE.CAN}
    deck = Presentation()
    deck.slide_width, deck.slide_height = emu(spec["size"][0]), emu(spec["size"][1])
    slide = deck.slides.add_slide(deck.slide_layouts[6])
    latin, asian = spec["font"]
    size, weight, shadow = spec["text_size"], spec["weight"], spec["shadow"]

    def write(frame, text, colour, px, bold=False, align=PP_ALIGN.CENTER):
        frame.word_wrap = True
        frame.margin_left = frame.margin_right = emu(4)
        frame.margin_top = frame.margin_bottom = emu(2)
        for n, line in enumerate(text.split("\n")):
            para = frame.paragraphs[0] if n == 0 else frame.add_paragraph()
            para.alignment = align
            run = para.add_run()
            run.text = line
            run.font.size = Pt(px * 0.75)
            run.font.bold = bold
            run.font.color.rgb = RGBColor.from_string(colour)
            run.font.name = latin
            props = run._r.get_or_add_rPr()
            props.append(props.makeelement(qn("a:ea"), {"typeface": asian}))

    def stroke(line, colour, px, dash, arrow=None, head="triangle"):
        line.color.rgb = RGBColor.from_string(colour)
        line.width = Pt(px * 0.75)
        if dash:
            line.dash_style = MSO_LINE.DASH
        if arrow in ("to", "both"):
            ln = line._get_or_add_ln()
            if arrow == "both":
                ln.append(ln.makeelement(qn("a:headEnd"), {"type": head}))
            ln.append(ln.makeelement(qn("a:tailEnd"), {"type": head}))

    for s in spec["shapes"]:
        x0, y0, x1, y1 = s["box"]
        shape = slide.shapes.add_shape(kinds[s["geometry"]], emu(x0), emu(y0), emu(x1 - x0), emu(y1 - y0))
        if s.get("fill"):
            shape.fill.solid()
            shape.fill.fore_color.rgb = RGBColor.from_string(s["fill"])
        else:
            shape.fill.background()
        if s.get("outline") is False:
            shape.line.fill.background()
        else:
            stroke(shape.line, s.get("line", "000000"), 1.5 if s.get("frame") else weight, s.get("dash"))
        if not shadow or s.get("frame") or not s.get("fill"):
            shape.shadow.inherit = False
        frame = shape.text_frame
        if s.get("frame") == "side":
            frame.vertical_anchor = MSO_ANCHOR.MIDDLE
            write(frame, s["text"], "404040", size, bold=True, align=PP_ALIGN.LEFT)
            frame.margin_left = emu(12)
        elif s.get("frame"):
            frame.vertical_anchor = MSO_ANCHOR.TOP
            write(frame, s["text"], "404040", size, bold=True, align=PP_ALIGN.LEFT)
            frame.margin_left, frame.margin_top = emu(12), emu(8)
        else:
            frame.vertical_anchor = MSO_ANCHOR.MIDDLE
            write(frame, s["text"], s.get("ink", "000000"), size)
    for c in spec["connectors"]:
        points = c["points"]
        if len(points) == 2:
            line = slide.shapes.add_connector(MSO_CONNECTOR.STRAIGHT, emu(points[0][0]), emu(points[0][1]), emu(points[1][0]), emu(points[1][1]))
        else:
            builder = slide.shapes.build_freeform(emu(points[0][0]), emu(points[0][1]), scale=1.0)
            builder.add_line_segments([(emu(x), emu(y)) for x, y in points[1:]], close=False)
            line = builder.convert_to_shape()
            line.fill.background()
        line.shadow.inherit = False
        stroke(line.line, spec["line"], weight, c.get("dash"), c["arrow"], spec["head"])
        if c.get("text"):
            x, y = c["text_at"]
            box = slide.shapes.add_textbox(emu(x - 50), emu(y - 4), emu(100), emu(22))
            write(box.text_frame, c["text"], "000000", size - 2)
            box.text_frame.word_wrap = False
    deck.save(path)


def ppt_job(rng, name, template, build):
    spec = DIAGRAMS[template](rng)
    spec.update(font=rng.choice(PPT_FONTS), text_size=rng.choice([14, 15, 16, 17]), weight=rng.choice([1.5, 2, 2, 3]), shadow=rng.random() < 0.3, line=rng.choice(["000000", "404040", "1F3864", "7F7F7F", "C00000"]), head=rng.choice(["triangle", "triangle", "arrow", "stealth"]))
    if rng.random() < 0.2:
        rng.choice([s for s in spec["shapes"] if not s.get("frame")])["dash"] = True
    zoom = rng.choice([1, 1.25, 1.5, 2])
    ppt_deck(spec, build / f"{name}.pptx", rng)
    return {"name": name, "spec": spec, "zoom": zoom, "deck": build / f"{name}.pptx", "png": build / f"{name}.png"}


def run_ppt(folder, jobs):
    build = folder / "build" / "ppt"
    script, listing = build / "export.ps1", build / "export.txt"
    script.write_text(PPT_PS, encoding="utf-8-sig")
    for job in jobs:
        job["png"].unlink(missing_ok=True)
    listing.write_text("".join(f"{j['deck']}\t{j['png']}\t{round(j['spec']['size'][0] * j['zoom'])}\t{round(j['spec']['size'][1] * j['zoom'])}\n" for j in jobs), encoding="utf-8-sig")
    done = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(script), "-List", str(listing)], capture_output=True, text=True)
    if done.stdout.strip() or done.stderr.strip():
        print(done.stdout[-2000:], done.stderr[-2000:])
    made = 0
    for job in jobs:
        if not job["png"].exists():
            print("not made:", job["name"])
            continue
        spec = job["spec"]
        image = Image.open(job["png"]).convert("RGB")
        z = image.width / spec["size"][0]
        shapes, texts = [], []
        for s in spec["shapes"]:
            x0, y0, x1, y1 = s["box"]
            item = {"geometry": s["geometry"], "text": s["text"], "box": [round(x0 * z), round(y0 * z), round((x1 - x0) * z), round((y1 - y0) * z)]}
            if s.get("fill"):
                item["fill"] = s["fill"]
            if s.get("inside"):
                item["inside"] = s["inside"]
            shapes.append(item)
            texts.append({"text": s["text"], "role": "shape", "box": list(item["box"])})
        connectors = []
        for c in spec["connectors"]:
            item = {"from": c["from"], "to": c["to"], "arrow": c["arrow"]}
            if c.get("text"):
                item["text"] = c["text"]
                texts.append({"text": c["text"], "role": "connector"})
            connectors.append(item)
        features = {"template": spec["template"], "maker": "ppt", "look": spec["look"], "shadow": spec["shadow"], "head": spec["head"], "scale": round(z, 3)}
        finish(folder, job["name"], image, {"category": "diagram", "kind": ["diagram"], "shapes": shapes, "connectors": connectors, "texts": texts, "features": features, "font": spec["font"][1]}, "colour")
        made += 1
    return made


# ---------------------------------------------------------------------------
# Photographs, renderings and graphics
# ---------------------------------------------------------------------------

WEB_DIR = Path("C:/Windows/Web")
LANDSCAPES = ["Screen/img102.jpg", "Wallpaper/ThemeC/img28.jpg", "Wallpaper/ThemeC/img29.jpg", "Wallpaper/ThemeC/img30.jpg", "Wallpaper/ThemeC/img31.jpg", "Wallpaper/Spotlight/img50.jpg"]
RENDERS = ["Wallpaper/ThemeB/img24.jpg", "Wallpaper/ThemeB/img25.jpg", "Wallpaper/ThemeB/img26.jpg", "Wallpaper/ThemeB/img27.jpg", "Wallpaper/ThemeD/img32.jpg", "Wallpaper/ThemeD/img33.jpg", "Wallpaper/ThemeD/img35.jpg", "Screen/img103.jpg"]
GLOWS = ["Wallpaper/ThemeA/img20.jpg", "Wallpaper/ThemeA/img21.jpg", "Wallpaper/ThemeA/img23.jpg"]


def crop_of(rng, source, least=0.3):
    """A part of a picture of C:/Windows/Web, at a size a document holds."""
    image = Image.open(WEB_DIR / source).convert("RGB")
    if image.width > 600:
        aspect = rng.choice([1.5, 1.33, 1.0, 1.78, 0.75])
        width = round(image.width * rng.uniform(least, 0.9))
        height = round(min(width / aspect, image.height * 0.95))
        width = round(height * aspect)
        x, y = rng.randrange(0, image.width - width + 1), rng.randrange(0, image.height - height + 1)
        image = image.crop((x, y, x + width, y + height))
        out = rng.choice([280, 360, 480, 640])
        image = image.resize((out, round(out * height / width)), Image.LANCZOS)
    return image


def real_photo(rng, name, folder, n):
    form = "landscape" if n % 2 else "render"
    pool = LANDSCAPES if form == "landscape" else RENDERS
    source = pool[(n // 2) % len(pool)]
    image = crop_of(rng, source, 0.35)
    finish(folder, name, image, {"category": "photo", "kind": ["photo"], "features": {"form": form, "maker": "real", "source": source}}, "clean", suffix=rng.choice(["jpg", "jpg", "png"]))


def font(file, size):
    return ImageFont.truetype(FONT_DIR + file, size)


def real_graphic(rng, name, folder, n):
    form = ["qr", "logo", "stamp", "glow", "barcode", "qr", "logo", "stamp", "glow", "icons", "glow"][(n - 1) % 11]
    texts, kinds = [], ["other"]
    if form == "glow":
        image = crop_of(rng, GLOWS[(n // 4) % len(GLOWS)], 0.25)
        kinds = ["photo", "other"]
    elif form == "qr":
        cells, unit = rng.choice([25, 29, 33]), rng.choice([6, 8, 10])
        bits = np.array([[rng.random() < 0.5 for _ in range(cells)] for _ in range(cells)])
        for r0, c0 in ((0, 0), (0, cells - 7), (cells - 7, 0)):
            bits[r0 : r0 + 7, c0 : c0 + 7] = True
            bits[r0 + 1 : r0 + 6, c0 + 1 : c0 + 6] = False
            bits[r0 + 2 : r0 + 5, c0 + 2 : c0 + 5] = True
        quiet = 4 * unit
        image = Image.new("RGB", (cells * unit + 2 * quiet,) * 2, "white")
        draw = ImageDraw.Draw(image)
        for r in range(cells):
            for c in range(cells):
                if bits[r, c]:
                    draw.rectangle((quiet + c * unit, quiet + r * unit, quiet + (c + 1) * unit - 1, quiet + (r + 1) * unit - 1), fill="black")
    elif form == "barcode":
        digits = "".join(str(rng.randrange(10)) for _ in range(13))
        image = Image.new("RGB", (380, 190), "white")
        draw = ImageDraw.Draw(image)
        x = 30
        while x < 350:
            wide = rng.choice([2, 2, 3, 4, 6])
            draw.rectangle((x, 20, x + wide - 1, 135), fill="black")
            x += wide + rng.choice([2, 3, 4, 5])
        shown = f"{digits[0]} {digits[1:7]} {digits[7:]}"
        box = draw.textbbox((190, 142), shown, font=font("consola.ttf", 26), anchor="mt")
        draw.text((190, 142), shown, font=font("consola.ttf", 26), fill="black", anchor="mt")
        texts.append({"text": shown, "role": "label", "box": [box[0], box[1], box[2] - box[0], box[3] - box[1]]})
        kinds = ["other", "text"]
    elif form == "logo":
        word = rng.choice(w.FIRMS)
        face = font("meiryob.ttc" if ord(word[0]) > 255 else "segoeuib.ttf", rng.choice([40, 52, 64]))
        probe = ImageDraw.Draw(Image.new("RGB", (10, 10)))
        width = round(probe.textlength(word, font=face))
        mark = face.size + 24
        image = Image.new("RGB", (40 + mark + 20 + width + 40, mark + 60), rng.choice(["#ffffff", "#ffffff", "#f4f1ea", "#10243e"]))
        dark = image.getpixel((0, 0))[0] < 100
        colour = rng.choice(["#d84315", "#00897b", "#1565c0", "#6a1b9a", "#f9a825"])
        draw = ImageDraw.Draw(image)
        if rng.random() < 0.5:
            draw.ellipse((40, 30, 40 + mark, 30 + mark), fill=colour)
            draw.ellipse((40 + mark * 0.3, 30 + mark * 0.3, 40 + mark * 0.7, 30 + mark * 0.7), fill=image.getpixel((0, 0)))
        else:
            draw.rounded_rectangle((40, 30, 40 + mark, 30 + mark), mark // 5, fill=colour)
            draw.polygon([(40 + mark * 0.25, 30 + mark * 0.75), (40 + mark * 0.5, 30 + mark * 0.2), (40 + mark * 0.75, 30 + mark * 0.75)], fill=image.getpixel((0, 0)))
        at = (40 + mark + 20, 30 + mark / 2)
        box = draw.textbbox(at, word, font=face, anchor="lm")
        draw.text(at, word, font=face, fill="#ffffff" if dark else "#222222", anchor="lm")
        texts.append({"text": word, "role": "title", "box": [round(box[0]), round(box[1]), round(box[2] - box[0]), round(box[3] - box[1])]})
        kinds = ["other", "text"]
    elif form == "stamp":
        size = rng.choice([150, 180, 220])
        red = rng.choice(["#d0021b", "#c62828", "#e53935"])
        image = Image.new("RGB", (size + 40, size + 40), "white")
        draw = ImageDraw.Draw(image)
        draw.ellipse((20, 20, 20 + size, 20 + size), outline=red, width=max(3, size // 45))
        third = size / 3
        for y in (20 + third, 20 + 2 * third):
            half = math.sqrt(max(0.0, (size / 2) ** 2 - (y - 20 - size / 2) ** 2))
            draw.line((20 + size / 2 - half, y, 20 + size / 2 + half, y), fill=red, width=max(2, size // 70))
        face = font("msmincho.ttc", round(size * 0.17))
        for text, y in ((rng.choice(["承認", "受領", "検収", "確認"]), 20 + third * 0.6), (f"{rng.randrange(6, 9)}.{rng.randrange(1, 13)}.{rng.randrange(1, 29)}", 20 + third * 1.5), (rng.choice(w.NAMES[:12]).split()[0], 20 + third * 2.4)):
            box = draw.textbbox((20 + size / 2, y), text, font=face, anchor="mm")
            draw.text((20 + size / 2, y), text, font=face, fill=red, anchor="mm")
            texts.append({"text": text, "role": "label", "box": [round(box[0]), round(box[1]), round(box[2] - box[0]), round(box[3] - box[1])]})
        kinds = ["other", "text"]
    else:
        unit = rng.choice([70, 90])
        image = Image.new("RGB", (4 * unit + 5 * 24, unit + 48), "white")
        draw = ImageDraw.Draw(image)
        tones = rng.sample(["#1565c0", "#d84315", "#2e7d32", "#6a1b9a", "#f9a825", "#00838f"], 4)
        for k in range(4):
            x, y = 24 + k * (unit + 24), 24
            if k == 0:
                draw.ellipse((x, y, x + unit, y + unit), fill=tones[k])
                draw.pieslice((x + unit * 0.2, y + unit * 0.2, x + unit * 0.8, y + unit * 0.8), -40, 220, fill="white")
            elif k == 1:
                star = [(x + unit / 2 + math.sin(a * math.pi / 5) * unit * (0.5 if a % 2 == 0 else 0.2), y + unit / 2 - math.cos(a * math.pi / 5) * unit * (0.5 if a % 2 == 0 else 0.2)) for a in range(10)]
                draw.polygon(star, fill=tones[k])
            elif k == 2:
                draw.polygon([(x + unit / 2, y), (x + unit, y + unit * 0.45), (x + unit * 0.82, y + unit * 0.45), (x + unit * 0.82, y + unit), (x + unit * 0.18, y + unit), (x + unit * 0.18, y + unit * 0.45), (x, y + unit * 0.45)], fill=tones[k])
            else:
                draw.ellipse((x + unit * 0.3, y, x + unit * 0.7, y + unit * 0.4), fill=tones[k])
                draw.pieslice((x, y + unit * 0.45, x + unit, y + unit * 1.55), 180, 360, fill=tones[k])
    finish(folder, name, image, {"category": "graphic", "kind": kinds, "texts": texts, "features": {"form": form, "maker": "real"}}, "clean")


# ---------------------------------------------------------------------------

TEXT_FORMS = ["article", "code", "notice", "chat", "small"]
GRAPHIC_FORMS = ["pie", "scatter", "area", "radar", "negative"]
PLAN = [
    ("web-table", 40), ("web-screen", 35), ("web-text", 30), ("web-emphasis", 25), ("web-marks", 25),
    ("mpl-chart-bar", 10), ("mpl-chart-grouped", 8), ("mpl-chart-stacked", 8), ("mpl-chart-hbar", 8), ("mpl-chart-line", 10), ("mpl-chart-combo", 6), ("mpl-graphic", 16),
    ("excel-chart-column", 8), ("excel-chart-bar", 5), ("excel-chart-stacked", 6), ("excel-chart-line", 7), ("excel-chart-combo", 4),
    ("ppt-diagram-cycle", 8), ("ppt-diagram-swimlane", 8), ("ppt-diagram-grid", 8), ("ppt-diagram-fan", 8), ("ppt-diagram-layers", 8),
    ("real-photo", 16), ("real-graphic", 11),
]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--only", help="make only the pictures whose ID begins so")
    parser.add_argument("--count", type=int)
    args = parser.parse_args()
    folder = args.out.resolve() / "pictures"
    for sub in ("images", "truth", "docs", "build/web", "build/excel", "build/ppt"):
        (folder / sub).mkdir(parents=True, exist_ok=True)
    web, excel, ppt, made = [], [], [], 0
    for prefix, count in PLAN:
        if args.only and not prefix.startswith(args.only):
            continue
        for n in range(1, (args.count or count) + 1):
            name = f"{prefix}-{n:03}"
            rng = random.Random(name)
            if prefix == "web-table":
                web.append(web_table(rng, name, n - 1))
            elif prefix == "web-screen":
                web.append(web_screen(rng, name))
            elif prefix == "web-text":
                web.append(web_text(rng, name, TEXT_FORMS[(n - 1) % len(TEXT_FORMS)]))
            elif prefix == "web-emphasis":
                web.append(web_emphasis(rng, name))
            elif prefix == "web-marks":
                web.append(web_marks(rng, name))
            elif prefix.startswith("mpl-chart-"):
                mpl_chart(rng, name, folder, prefix.rsplit("-", 1)[1])
                made += 1
            elif prefix == "mpl-graphic":
                mpl_graphic(rng, name, folder, GRAPHIC_FORMS[(n - 1) % len(GRAPHIC_FORMS)])
                made += 1
            elif prefix.startswith("excel-chart-"):
                excel.append(excel_job(rng, name, prefix.rsplit("-", 1)[1], folder / "build" / "excel"))
            elif prefix.startswith("ppt-diagram-"):
                ppt.append(ppt_job(rng, name, prefix.rsplit("-", 1)[1], folder / "build" / "ppt"))
            elif prefix == "real-photo":
                real_photo(rng, name, folder, n)
                made += 1
            elif prefix == "real-graphic":
                real_graphic(rng, name, folder, n)
                made += 1
    if web:
        made += run_web(folder, web)
    if excel:
        made += run_excel(folder, excel)
    if ppt:
        made += run_ppt(folder, ppt)
    print(f"{made} pictures in {folder}")


if __name__ == "__main__":
    main()
