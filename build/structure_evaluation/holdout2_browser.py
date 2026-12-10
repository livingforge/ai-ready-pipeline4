"""The pictures of the second hold-out corpus that a browser draws
(gen_holdout2_pictures.py): pages of HTML, mermaid, rough.js, Chart.js and
ECharts shown by headless Chrome, which a Node script drives through
puppeteer-core. Every page reports where its elements stand, the texts its
canvases drew and what its chart objects hold, so the record of a picture
is read back from what was drawn.
"""

import calendar
import html
import json
import math
import subprocess
from pathlib import Path

from PIL import Image

import holdout2_words_pictures as w

E = html.escape
FONT_DIR = "C:/Windows/Fonts/"
# Faces a page names by file, so that it does not depend on how the system calls them.
FACES = {"h2pop": "HGRPP1.TTC", "h2gyo": "HGRGY.TTC", "h2kai": "HGRSKP.TTF", "h2maru": "HGRSMP.TTF", "h2kyo": "UDDigiKyokashoN-R.ttc", "h2bizm": "BIZ-UDMinchoM.ttc"}
GOTHIC = ["Yu Gothic UI", "Meiryo", "BIZ UDPGothic", "MS PGothic", "h2maru"]
MINCHO = ["Yu Mincho", "h2bizm", "MS PMincho"]
LIBS = {
    "mermaid": "mermaid/dist/mermaid.min.js", "rough": "roughjs/bundled/rough.js", "chartjs": "chart.js/dist/chart.umd.js",
    "datalabels": "chartjs-plugin-datalabels/dist/chartjs-plugin-datalabels.min.js", "echarts": "echarts/dist/echarts.min.js",
}

HOOK = r"""
(function(){
  const rec = []; window.__canvasTexts = rec;
  const P = CanvasRenderingContext2D.prototype;
  for (const fn of ['fillText', 'strokeText']) {
    const orig = P[fn];
    P[fn] = function(text, x, y, ...rest) {
      try {
        const s = String(text);
        if (s.trim()) {
          const m = this.measureText(s), t = this.getTransform();
          const pts = [[x - m.actualBoundingBoxLeft, y - m.actualBoundingBoxAscent], [x + m.actualBoundingBoxRight, y - m.actualBoundingBoxAscent], [x + m.actualBoundingBoxRight, y + m.actualBoundingBoxDescent], [x - m.actualBoundingBoxLeft, y + m.actualBoundingBoxDescent]].map(([a, b]) => [t.a * a + t.c * b + t.e, t.b * a + t.d * b + t.f]);
          rec.push({canvas: this.canvas, text: s, pts});
        }
      } catch (e) {}
      return orig.call(this, text, x, y, ...rest);
    };
  }
})();
"""

RUNNER = r"""
window.__collect = function() {
  const root = document.getElementById('root').getBoundingClientRect();
  const rel = r => [r.left - root.left, r.top - root.top, r.width, r.height];
  const items = {};
  document.querySelectorAll('[data-i]').forEach(e => {
    let r = e.getBoundingClientRect();
    if (e.dataset.t) {
      const g = document.createRange(); g.selectNodeContents(e);
      const rs = [...g.getClientRects()].filter(q => q.width > 0 && q.height > 0);
      if (rs.length) {
        const l = Math.min(...rs.map(q => q.left)), t = Math.min(...rs.map(q => q.top)), rr = Math.max(...rs.map(q => q.right)), b = Math.max(...rs.map(q => q.bottom));
        r = {left: l, top: t, width: rr - l, height: b - t};
      }
    }
    items[e.dataset.i] = rel(r);
  });
  const seen = new Set(), canvas = [];
  for (const c of window.__canvasTexts) {
    if (!c.canvas.isConnected) continue;
    const q = c.canvas.getBoundingClientRect(), k = q.width / c.canvas.width;
    const xs = c.pts.map(p => p[0] * k + q.left - root.left), ys = c.pts.map(p => p[1] * k + q.top - root.top);
    const box = [Math.min(...xs), Math.min(...ys), Math.max(...xs) - Math.min(...xs), Math.max(...ys) - Math.min(...ys)];
    const key = c.text + '|' + box.map(Math.round).join(',');
    if (seen.has(key)) continue;
    seen.add(key); canvas.push({text: c.text, box});
  }
  const svg = [];
  if (window.__svgTexts) document.querySelectorAll('#root svg text').forEach(e => { if (e.textContent.trim()) svg.push({text: e.textContent, box: rel(e.getBoundingClientRect())}); });
  return {root: [root.left, root.top, root.width, root.height], items, canvas, svg, extra: window.__extra || null};
};
window.addEventListener('load', async () => {
  try {
    await document.fonts.ready;
    if (window.__main) await window.__main();
    await document.fonts.ready;
    await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
    window.__report = window.__collect();
  } catch (e) { window.__report = {error: String(e && e.stack || e)}; }
  window.__ready = true;
});
"""

DRIVER = r"""
const fs = require('fs');
const [modules, chrome, list, profile] = process.argv.slice(2);
const puppeteer = require(modules + '/puppeteer-core');
(async () => {
  const jobs = JSON.parse(fs.readFileSync(list, 'utf8'));
  const browser = await puppeteer.launch({executablePath: chrome, headless: true, userDataDir: profile, args: ['--allow-file-access-from-files', '--hide-scrollbars', '--disable-lcd-text', '--force-color-profile=srgb']});
  let next = 0;
  async function lane() {
    while (next < jobs.length) {
      const job = jobs[next++];
      let done = false;
      for (let attempt = 0; attempt < 3 && !done; attempt++) {
        const page = await browser.newPage();
        try {
          await page.setViewport({width: job.width, height: job.height, deviceScaleFactor: job.dsf});
          await page.goto(job.url, {waitUntil: 'load', timeout: 60000});
          await page.waitForFunction('window.__ready === true', {timeout: 60000});
          const report = await page.evaluate('window.__report');
          if (report.error) throw new Error(report.error);
          const [x, y, width, height] = report.root;
          await page.screenshot({path: job.png, clip: {x, y, width: Math.ceil(width), height: Math.ceil(height)}, captureBeyondViewport: true});
          fs.writeFileSync(job.json, JSON.stringify(report));
          done = true;
        } catch (e) { console.log('FAILED ' + job.name + ' ' + String(e).slice(0, 600)); }
        await page.close();
      }
    }
  }
  await Promise.all([lane(), lane(), lane(), lane()]);
  await browser.close();
})();
"""


class Page:
    """A page: what is registered with `reg` gets its place (`box`) in the
    picture once Chrome has shown the page; `after(report)` may add to the
    record what the page reports of itself."""

    def __init__(self, rng, name, width, ground="#ffffff", ink="#222222", size=None, pad=None, font=None, dsf=None):
        self.rng, self.name, self.width, self.ground, self.ink = rng, name, width, ground, ink
        self.font = font or rng.choice(GOTHIC)
        self.size = size or rng.choice([14, 15, 16, 18])
        self.pad = pad if pad is not None else rng.choice([12, 18, 24])
        self.dsf = dsf or rng.choice([1, 1, 1.25, 1.5, 2])
        self.css, self.body, self.items, self.texts, self.truth = [], [], [], [], {}
        self.libs, self.script, self.after, self.pool, self.small = [], "", None, "plain", None

    def reg(self, item, tight=False):
        self.items.append(item)
        return f' data-i="{len(self.items) - 1}"' + (' data-t="1"' if tight else "")

    def t(self, text, role, place=True):
        """Records a text drawn; gives the attribute that reports its place."""
        item = {"text": text, "role": role}
        self.texts.append(item)
        return self.reg(item, True) if place else ""

    def html(self, modules):
        faces = "".join(f"@font-face{{font-family:'{name}';src:url('file:///{FONT_DIR}{file}')}}" for name, file in FACES.items())
        libs = "".join(f'<script src="{(Path(modules) / LIBS[lib]).as_uri()}"></script>' for lib in self.libs)
        return (
            f'<!DOCTYPE html><html lang="ja"><head><meta charset="utf-8"><style>{faces}html,body{{margin:0;padding:0;background:{self.ground}}}'
            f"body{{width:{self.width}px;font-family:'{self.font}','Yu Gothic UI',sans-serif;font-size:{self.size}px;color:{self.ink};line-height:1.6}}"
            f"#root{{display:inline-block;position:relative;isolation:isolate;box-sizing:border-box;max-width:{self.width}px;padding:{self.pad}px;background:{self.ground}}}"
            + "".join(self.css) + f"</style><script>{HOOK}</script>{libs}</head><body><div id=\"root\">" + "".join(self.body)
            + f"</div><script>window.__main = async () => {{ {self.script} }};</script><script>{RUNNER}</script></body></html>"
        )


def run_pages(build, pages, modules, chrome):
    """Shows each page; gives (name, picture, record, pool, smallest text) of those made."""
    build.mkdir(parents=True, exist_ok=True)
    jobs = []
    for page in pages:
        source = build / f"{page.name}.html"
        source.write_text(page.html(modules), encoding="utf-8")
        for suffix in ("png", "json"):
            (build / f"{page.name}.{suffix}").unlink(missing_ok=True)
        jobs.append({"name": page.name, "url": source.as_uri(), "png": str(build / f"{page.name}.png"), "json": str(build / f"{page.name}.json"), "width": page.width + 40, "height": 900, "dsf": page.dsf})
    (build / "jobs.json").write_text(json.dumps(jobs), encoding="utf-8")
    (build / "driver.js").write_text(DRIVER, encoding="utf-8")
    done = subprocess.run(["node", str(build / "driver.js"), str(modules), str(chrome), str(build / "jobs.json"), str(build / "chrome-profile")], capture_output=True, text=True, encoding="utf-8", errors="replace")
    if done.stdout.strip() or done.stderr.strip():
        print(done.stdout[-3000:], done.stderr[-3000:])
    out = []
    for page in pages:
        shot, answer = build / f"{page.name}.png", build / f"{page.name}.json"
        if not shot.exists() or not answer.exists():
            print("not made:", page.name)
            continue
        report = json.loads(answer.read_text(encoding="utf-8"))
        z = page.dsf

        def px(box):
            return [round(box[0] * z), round(box[1] * z), round(box[2] * z), round(box[3] * z)]

        for n, item in enumerate(page.items):
            item["box"] = px(report["items"][str(n)])
        truth = {**page.truth, "texts": page.texts}
        if page.after:
            page.after(report, truth, px)
        truth.setdefault("font", page.font)
        truth["features"] = {**truth.get("features", {}), "scale": z}
        out.append((page.name, Image.open(shot).convert("RGB"), truth, page.pool, (page.small or page.size) * z))
    return out


def join(sentences):
    """Sentences as one paragraph: Latin ones with a space between."""
    return "".join(s + (" " if ord(s[0]) < 128 else "") for s in sentences).strip()


def covered(t):
    out = set()
    for r, c, rs, cs in t["merges"]:
        out |= {(r + i, c + j) for i in range(rs) for j in range(cs)} - {(r, c)}
    return out


# ---------------------------------------------------------------------------
# Tables
# ---------------------------------------------------------------------------

TABLE_LOOKS = ["gaps", "double", "rounded", "rotated", "heat", "calendar", "timetable", "linescore", "gaps", "rounded"]
EVENTS = ["定休日", "朝市", "収穫祭", "棚卸し", "読み聞かせ", "記録会", "満室", "蔵出し", "試食会", "休館日", "特売日", "田植え"]
LESSONS = ["パン教室", "そば打ち", "ヨガ", "水泳", "卓球", "読書会", "英会話", "陶芸", "料理教室", "体操", "合唱", "書道"]


def special_table(rng, look):
    """The tables that are of a kind of their own: (table, numeric columns, classes of cells)."""
    t = {"merges": [], "note": None}
    marks = {}
    if look == "heat":
        rows = rng.sample(rng.choice([w.CROPS, w.SECTIONS, w.GENRES, w.ROOMS]), rng.randrange(4, 7))
        cols = rng.choice([w.MONTHS[: rng.randrange(5, 9)], w.WEEKDAYS, ["6時", "9時", "12時", "15時", "18時", "21時"]])
        corner = rng.choice(["", "", "品目", "区分"])
        grid = [[corner] + list(cols)]
        for name in rows:
            line = [name]
            for _ in cols:
                value = rng.randrange(0, 100)
                marks[(len(grid), len(line))] = value
                line.append(str(value))
            grid.append(line)
        t.update(kind="matrix", grid=grid, header_rows=1, key_cols=1, title=rng.choice(["時間帯別の来店客数", "月別の出荷量（箱）", "曜日別の貸出冊数", "稼働率（%）"]) if rng.random() < 0.7 else None)
        return t, [False] + [True] * len(cols), marks
    if look == "calendar":
        year, month = rng.choice([2026, 2027]), rng.randrange(1, 13)
        first = rng.choice([6, 6, 0])  # the week begins on Sunday, or on Monday
        heads = ["日", "月", "火", "水", "木", "金", "土"] if first == 6 else ["月", "火", "水", "木", "金", "土", "日"]
        if rng.random() < 0.2:
            heads = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"] if first == 6 else ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        weeks = calendar.Calendar(first).monthdayscalendar(year, month)
        noted = {day: rng.choice(EVENTS) for day in rng.sample(range(1, 28), rng.randrange(2, 6))} if rng.random() < 0.75 else {}
        grid = [heads] + [["" if day == 0 else (f"{day}\n{noted[day]}" if day in noted else str(day)) for day in week] for week in weeks]
        for c, head in enumerate(heads):
            if head in ("日", "Sun"):
                marks[c] = "sun"
            if head in ("土", "Sat"):
                marks[c] = "sat"
        t.update(kind="calendar", grid=grid, header_rows=1, key_cols=None, title=rng.choice([f"{year}年{month}月", f"{month}月の予定", f"{year}年 {month}月 営業カレンダー"]))
        return t, [False] * 7, marks
    if look == "timetable":
        if rng.random() < 0.5:
            # What takes place in which room at which hour: some take two hours.
            cols = rng.choice([["月", "火", "水", "木", "金"], ["第1会議室", "調理室", "多目的ホール", "和室"], ["Aコート", "Bコート", "Cコート"]])
            hours = [f"{h}:00" for h in range(rng.choice([9, 10, 13]), 21)][: rng.randrange(4, 7)]
            grid = [[rng.choice(["時間", "時刻", ""])] + cols] + [[h] + [""] * len(cols) for h in hours]
            for c in range(1, len(cols) + 1):
                r = 1
                while r <= len(hours):
                    roll = rng.random()
                    if roll < 0.45:
                        grid[r][c] = rng.choice(LESSONS)
                        if r < len(hours) and rng.random() < 0.4:
                            t["merges"].append([r, c, 2, 1])
                            r += 1
                    r += 1
            t.update(kind="timetable", grid=grid, header_rows=1, key_cols=1, title=rng.choice(["施設の利用予定", "今週の教室", "体育館の割当", None]))
            return t, [False] * (len(cols) + 1), marks
        # The minutes at which a bus leaves in each hour.
        cols = rng.choice([["平日", "土曜", "日祝"], ["平日", "土休日"], ["Weekdays", "Weekends"]])
        grid = [[rng.choice(["時", "時", "Hour"])] + cols]
        for hour in range(rng.choice([5, 6, 7]), rng.choice([20, 22, 23])):
            if rng.random() < 0.45:
                continue
            grid.append([str(hour)] + [" ".join(f"{m:02}" for m in sorted(rng.sample(range(0, 60, 5), rng.randrange(1, 5)))) if rng.random() < 0.9 else "" for _ in cols])
        grid = grid[:9]
        t.update(kind="timetable", grid=grid, header_rows=1, key_cols=1, title=rng.choice(["駅前ゆき 時刻表", "送迎バス 時刻表", "温泉口 のりば", "Shuttle to the station"]))
        return t, [True] + [False] * len(cols), marks
    # The runs of each inning.
    innings = rng.choice([7, 9, 9])
    teams = rng.sample(w.TEAMS, 2)
    grid = [[rng.choice(["", "チーム"])] + [str(i + 1) for i in range(innings)] + ["計", "安", "失"]]
    for n, team in enumerate(teams):
        runs = [rng.choice([0, 0, 0, 0, 1, 1, 2, 3]) for _ in range(innings)]
        line = [str(v) for v in runs]
        if n == 1 and rng.random() < 0.5:
            line[-1] = "X"
            runs[-1] = 0
        grid.append([team] + line + [str(sum(runs)), str(rng.randrange(3, 15)), str(rng.randrange(0, 4))])
    t.update(kind="linescore", grid=grid, header_rows=1, key_cols=1, title=rng.choice([None, "決勝", "第2試合", "準決勝 第1試合"]))
    return t, [False] + [True] * (innings + 3), marks


def heat_colour(value, hue):
    low, high = (255, 255, 255), hue
    k = value / 99
    return tuple(round(low[i] + (high[i] - low[i]) * k) for i in range(3))


def chrome_table(rng, name, n):
    look = TABLE_LOOKS[n % len(TABLE_LOOKS)]
    marks = {}
    if look in ("heat", "calendar", "timetable", "linescore"):
        t, numeric, marks = special_table(rng, look)
    else:
        kind = ["simple", "totals", "grouped", "rowgroup"][(n // len(TABLE_LOOKS) + n) % 4]
        if look == "rotated":
            kind = ["simple", "totals"][n // len(TABLE_LOOKS) % 2]
        t, numeric = w.make_table(rng, kind)
    serif = look in ("double",) and rng.random() < 0.6
    p = Page(rng, name, 1100, size=rng.choice([14, 15, 16, 17]), font=rng.choice(MINCHO) if serif else None)
    pad = f"{rng.choice([5, 7, 9])}px {rng.choice([9, 12, 15])}px"
    css = "table{border-collapse:collapse}td,th{padding:%s;white-space:nowrap;font-weight:normal;text-align:left;vertical-align:middle}td.n{text-align:right}th.h{text-align:center}.cap{margin:0 0 7px 2px;font-weight:600}.note{margin:7px 0 0 2px;font-size:92%%}" % pad
    ruled = True
    accent = rng.choice(["#7b3f00", "#00695c", "#4527a0", "#ad1457", "#33691e", "#01579b", "#5d4037"])
    soft = rng.choice(["#f3ece2", "#e6f2ef", "#ece8f6", "#fbe9ef", "#eef4e4", "#e5eff7"])
    if look == "gaps":
        gap = rng.choice([3, 4, 6])
        css += f"table{{border-collapse:separate;border-spacing:{gap}px}}td{{background:{soft}}}th{{background:{accent};color:#fff;font-weight:600}}"
        if rng.random() < 0.5:
            css += "td,th{border-radius:4px}"
        ruled = False
    elif look == "double":
        css += f"table{{border:4px double {accent}}}td,th{{border:1px solid #777}}th.h{{border-bottom:3px double #555;font-weight:600}}"
    elif look == "rounded":
        css += f".frame{{display:inline-block;border:2px solid {accent};border-radius:14px;overflow:hidden}}td,th{{border-right:1px solid #c9c9c9;border-bottom:1px solid #c9c9c9}}tr>*:last-child{{border-right:none}}tr:last-child>*{{border-bottom:none}}th{{background:{soft};font-weight:600}}"
    elif look == "rotated":
        css += "td,th{border:1px solid #8a8a8a}th.h{font-weight:600;vertical-align:bottom;padding:8px 6px}th.h span{writing-mode:vertical-rl;white-space:nowrap}" + f"th{{background:{soft}}}"
    elif look == "heat":
        lines = rng.random() < 0.5
        css += ("td,th{border:1px solid #9e9e9e}" if lines else "td,th{border:2px solid #fff}") + "td.n{text-align:center;min-width:2.2em}th{font-weight:600}"
        ruled = lines
    elif look == "calendar":
        p.size = rng.choice([14, 15, 16])
        css += f"td,th{{border:1px solid #9a9a9a}}td{{vertical-align:top;width:{rng.choice([4.2, 5, 5.6])}em;height:{rng.choice([3.2, 3.8])}em;white-space:pre-line;line-height:1.35}}th.h{{background:{soft};font-weight:600}}.sun{{color:#c62828}}.sat{{color:#1565c0}}.cap{{font-size:125%;text-align:center}}"
    elif look == "timetable":
        css += f"td,th{{border:1px solid #7d7d7d}}th{{background:{soft};font-weight:600}}td.m{{background:{rng.choice(['#fff3c4', '#d7ecff', '#dff3d8', '#f6dcea'])};text-align:center}}"
    elif look == "linescore":
        board, chalk = rng.choice([("#0b3d2e", "#f5f5f5"), ("#1b1b1b", "#ffd54f"), ("#102a54", "#ffffff")])
        p.font = rng.choice(["Consolas", "MS Gothic", "Yu Gothic UI"])
        css += f"table{{background:{board};color:{chalk}}}td,th{{border:1px solid {chalk}99;text-align:center;min-width:1.4em;font-weight:600}}td.n{{text-align:center}}.cap{{margin-bottom:6px}}"
    grid = t["grid"]
    hidden = covered(t)
    spans = {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
    hue = rng.choice([(198, 40, 40), (21, 101, 192), (46, 125, 50), (239, 108, 0), (106, 27, 154)])
    out = []
    if t.get("title"):
        out.append(f'<div class="cap"><span{p.t(t["title"], "caption")}>{E(t["title"])}</span></div>')
    out.append(('<div class="frame">' if look == "rounded" else "") + f"<table{p.reg(t)}>")
    for r, row in enumerate(grid):
        out.append("<tr>")
        for c, text in enumerate(row):
            if (r, c) in hidden:
                continue
            rs, cs = spans.get((r, c), (1, 1))
            span = (f' rowspan="{rs}"' if rs > 1 else "") + (f' colspan="{cs}"' if cs > 1 else "")
            head = r < t["header_rows"]
            tag = "th" if head or (c < (t.get("key_cols") or 0) and look in ("heat", "timetable", "linescore")) else "td"
            cls = "h" if head else "n" if numeric[c] and cs == 1 else ""
            style = ""
            if look == "heat" and (r, c) in marks:
                colour = heat_colour(marks[(r, c)], hue)
                dark = sum(colour) < 380
                style = f' style="background:rgb{colour};color:{"#fff" if dark else "#222"}"'
            if look == "calendar" and c in marks:
                cls += " " + marks[c]
            if look == "timetable" and text and not head and c > 0 and t["kind"] == "timetable" and not numeric[0]:
                cls += " m"
            inner = E(text) if text else "&nbsp;"
            place = p.t(text, "cell") if text else ""
            out.append(f'<{tag} class="{cls.strip()}"{span}{style}><span{place}>{inner}</span></{tag}>')
        out.append("</tr>")
    out.append("</table>" + ("</div>" if look == "rounded" else ""))
    if t.get("note"):
        out.append(f'<div class="note"><span{p.t(t["note"], "note")}>{E(t["note"])}</span></div>')
    if look == "calendar":
        css += "td span,th span{white-space:pre-line}"
    p.css.append(css)
    p.body += out
    t["rules"] = look
    t.setdefault("title", None)
    p.truth = {"category": "table", "kind": ["table"] if ruled else ["table", "text"], "tables": [t], "features": {"rules": look, "table_kind": t["kind"], "maker": "chrome"}}
    return p


# ---------------------------------------------------------------------------
# Text
# ---------------------------------------------------------------------------

TEXT_FORMS = ["receipt", "card", "poster", "vertical", "slide", "terminal", "mixed", "memo"]


def span(p, text, role, cls="", style=""):
    return f'<span class="{cls}" style="{style}"{p.t(text, role)}>{E(text)}</span>'


def chrome_text(rng, name, form):
    kinds = ["text"]
    if form == "receipt":
        kinds = ["text", "table"]
        shop, goods = rng.choice(w.RECEIPT_ITEMS)
        p = Page(rng, name, rng.choice([300, 330, 360]), ground=rng.choice(["#fbfbf6", "#f6f4ee", "#ffffff"]), ink=rng.choice(["#2b2b2b", "#3a3a44", "#444444"]), size=rng.choice([14, 15, 16]), pad=18, font=rng.choice(["MS Gothic", "BIZ UDGothic", "Yu Gothic UI", "h2maru"]))
        p.css.append(f"#root{{width:{p.width}px}}.c{{text-align:center}}.big{{font-size:140%;font-weight:700}}.row{{display:flex;justify-content:space-between}}hr{{border:none;border-top:1px dashed {p.ink};margin:7px 0}}.sum{{font-size:125%;font-weight:700}}.s{{font-size:92%}}")
        latin = ord(shop[0]) < 128
        bought = [(item, price, rng.choice([1, 1, 1, 2, 3])) for item, price in rng.sample(goods, rng.randrange(3, min(6, len(goods)) + 1))]
        total = sum(price * count for _, price, count in bought)
        tax = total * 10 // 110
        paid = (total // 1000 + 1) * 1000
        out = [f'<div class="c big">{span(p, shop, "title")}</div>']
        out.append(f'<div class="c s">{span(p, rng.choice(w.TOWNS) + f"{rng.randrange(100, 4999)}-{rng.randrange(1, 30)}", "line")}</div>')
        out.append(f'<div class="c s">{span(p, f"TEL 0{rng.randrange(120, 999)}-{rng.randrange(20, 99)}-{rng.randrange(1000, 9999)}", "line")}</div><hr>')
        when = f"2026年{rng.randrange(1, 13)}月{rng.randrange(1, 29)}日 {rng.randrange(9, 21)}:{rng.randrange(10, 59)}"
        out.append(f'<div class="row s">{span(p, when, "line")}{span(p, f"レジ{rng.randrange(1, 5):02}", "line")}</div><hr>')
        for item, price, count in bought:
            out.append(f'<div class="row">{span(p, item, "line")}{span(p, f"¥{price * count:,}", "line")}</div>')
            if count > 1:
                out.append(f'<div class="s" style="padding-left:1.5em">{span(p, f"{count}点 × ¥{price:,}", "line")}</div>')
        out.append("<hr>")
        rows = [("小計" if not latin else "Subtotal", f"¥{total:,}", ""), ("(内消費税10%" if not latin else "(Tax 10%", f"¥{tax:,})", "s"), ("合計" if not latin else "TOTAL", f"¥{total:,}", "sum"), ("お預り" if not latin else "Cash", f"¥{paid:,}", ""), ("お釣り" if not latin else "Change", f"¥{paid - total:,}", "")]
        for label, value, cls in rows:
            out.append(f'<div class="row {cls}">{span(p, label, "line")}{span(p, value, "line")}</div>')
        out.append(f'<hr><div class="c s">{span(p, rng.choice(["毎度ありがとうございます", "またのご来店をお待ちしております", "Thank you! Please come again", "領収証"]), "line")}</div>')
        p.body += out
    elif form == "card":
        kinds = ["text", "other"]
        serif = rng.random() < 0.5
        p = Page(rng, name, 546, size=13, pad=0, font=rng.choice(MINCHO) if serif else rng.choice(GOTHIC[:3]), ground="#ffffff")
        accent = rng.choice(["#8d1c1c", "#0d47a1", "#1b5e20", "#4a148c", "#37474f", "#bf360c"])
        centred = rng.random() < 0.4
        p.css.append(f"#root{{width:546px;height:330px;border:1px solid #bdbdbd;padding:{rng.choice([30, 38])}px {rng.choice([38, 46])}px;{'text-align:center' if centred else ''}}}.firm{{font-size:16px;color:{accent};font-weight:600}}.role{{margin-top:{rng.choice([34, 44])}px;font-size:13px}}.name{{font-size:{rng.choice([28, 30, 32])}px;letter-spacing:0.25em;line-height:1.5}}.rom{{font-size:13px;letter-spacing:0.12em;color:#555}}.foot{{position:absolute;left:{'0' if centred else '46px'};right:0;bottom:26px;font-size:13px;line-height:1.55}}.mark{{position:absolute;right:38px;top:30px;width:44px;height:44px;background:{accent};border-radius:{rng.choice(['50%', '8px', '0 22px 0 22px'])}}}")
        person = rng.choice(w.PEOPLE)
        firm = rng.choice(w.FIRMS)
        mail = f"{rng.choice(['info', 'contact', 'desk', 'hello'])}@{rng.choice(['asagiri-foods', 'hinata-farm', 'hokuto-travel', 'tsumugi-shop'])}.example.jp"
        out = ['<div class="mark"></div>' if not centred else "", f'<div class="firm">{span(p, firm, "line")}</div>', f'<div class="role">{span(p, rng.choice(w.CARD_ROLES), "line")}</div>', f'<div class="name">{span(p, person, "title")}</div>']
        out.append('<div class="foot">' + "<br>".join([span(p, f"〒{rng.randrange(100, 999)}-{rng.randrange(1000, 9999)} {rng.choice(w.TOWNS)}{rng.randrange(100, 4999)}-{rng.randrange(1, 30)}", "line"), span(p, f"TEL 0{rng.randrange(120, 999)}-{rng.randrange(20, 99)}-{rng.randrange(1000, 9999)}", "line") + "　" + span(p, f"FAX 0{rng.randrange(120, 999)}-{rng.randrange(20, 99)}-{rng.randrange(1000, 9999)}", "line"), span(p, "E-mail " + mail, "line")]) + "</div>")
        p.body += out
    elif form == "poster":
        kinds = ["text", "other"]
        title, catch, when, where, extra = rng.choice(w.POSTERS)
        ground, ink, accent = rng.choice([("#fff4d6", "#3e2723", "#d84315"), ("#1a237e", "#ffffff", "#ffeb3b"), ("#e8f5e9", "#1b5e20", "#e65100"), ("#fce4ec", "#4a148c", "#c2185b"), ("#263238", "#eceff1", "#ffab40"), ("#fffde7", "#212121", "#c62828")])
        display = rng.choice(["h2pop", "h2pop", "h2gyo", "h2kai", "h2maru"])
        p = Page(rng, name, rng.choice([560, 620, 680]), ground=ground, ink=ink, size=20, pad=rng.choice([28, 36]), dsf=rng.choice([1, 1, 1.25]))
        big = rng.choice([54, 62, 70]) if len(title) <= 8 else rng.choice([40, 46])
        p.css.append(f"#root{{width:{p.width}px;text-align:center}}.t{{font-family:'{display}';font-size:{big}px;color:{accent};line-height:1.25;{'text-shadow:3px 3px 0 rgba(0,0,0,.25);' if rng.random() < 0.5 else ''}}}.c{{font-size:22px;margin:10px 0 18px}}.w{{font-size:28px;font-weight:700}}.p{{font-size:22px;margin:6px 0 16px}}.x{{display:inline-block;font-size:20px;padding:4px 22px;border-radius:999px;background:{accent};color:{ground};font-weight:700}}.band{{height:10px;background:{accent};margin:0 0 18px}}")
        p.body += ['<div class="band"></div>' if rng.random() < 0.5 else "", f'<div class="t">{span(p, title, "title")}</div>', f'<div class="c">{span(p, catch, "line")}</div>', f'<div class="w">{span(p, when, "line")}</div>', f'<div class="p">{span(p, where, "line")}</div>', f'<div>{span(p, extra, "line", "x")}</div>']
        p.small = 20
    elif form == "vertical":
        face = rng.choice(MINCHO + ["h2kai", "h2kyo"])
        p = Page(rng, name, 900, size=rng.choice([18, 20, 22]), pad=rng.choice([24, 32]), font=face, ground=rng.choice(["#ffffff", "#fbf8f0", "#f7f4ea"]))
        p.css.append(f"#root{{writing-mode:vertical-rl;height:{rng.choice([420, 480, 540])}px;line-height:1.9}}h2{{font-size:125%;margin:0 0 0 18px;font-weight:700}}p{{margin:0 0 0 14px;text-indent:1em}}")
        out = []
        if rng.random() < 0.7:
            head = rng.choice(w.VERTICAL_TITLES)
            out.append(f"<h2>{span(p, head, 'title')}</h2>")
        for text in rng.sample(w.VERTICAL, rng.randrange(2, 4)):
            out.append(f"<p>{span(p, text, 'para')}</p>")
        p.body += out
    elif form == "slide":
        kinds = ["text", "other"]
        title, bullets = rng.choice(w.SLIDES)
        theme = rng.choice(["band", "line", "dark", "side"])
        ground, ink = ("#1f2937", "#f3f4f6") if theme == "dark" else ("#ffffff", "#222222")
        accent = rng.choice(["#00796b", "#c62828", "#283593", "#ef6c00", "#6a1b9a"])
        p = Page(rng, name, 800, ground=ground, ink=ink, size=22, pad=0, font=rng.choice(GOTHIC[:3]), dsf=rng.choice([1, 1, 1.25]))
        css = f"#root{{width:800px;height:450px;border:1px solid #9e9e9e}}h1{{margin:0;font-size:{rng.choice([30, 32, 34])}px;line-height:1.3}}ul{{list-style:none;margin:26px 0 0;padding:0 56px}}li{{margin:0 0 14px;padding-left:1.3em;position:relative}}li::before{{content:'';position:absolute;left:0;top:0.55em;width:0.5em;height:0.5em;background:{accent};border-radius:{rng.choice(['50%', '0'])}}}.foot{{position:absolute;left:40px;right:40px;bottom:14px;display:flex;justify-content:space-between;font-size:14px;color:#8a8a8a}}"
        if theme == "band":
            css += f".head{{background:{accent};color:#fff;padding:22px 40px}}"
        elif theme == "side":
            css += f".head{{padding:30px 40px 0 56px}}#root::before{{content:'';position:absolute;left:0;top:0;bottom:0;width:18px;background:{accent}}}"
        else:
            css += f".head{{padding:30px 40px 12px;border-bottom:4px solid {accent};margin:0 40px;padding-left:0}}"
        p.css.append(css)
        out = [f'<div class="head"><h1>{span(p, title, "title")}</h1></div><ul>'] + [f"<li>{span(p, b, 'list')}</li>" for b in bullets] + ["</ul>"]
        out.append(f'<div class="foot">{span(p, rng.choice(w.FIRMS), "line")}{span(p, f"{rng.randrange(2, 12)} / {rng.randrange(12, 30)}", "line")}</div>')
        p.body += out
        p.small = 14
    elif form == "terminal":
        editor = rng.random() < 0.45
        ground, ink = rng.choice([("#0c0c0c", "#cccccc"), ("#1e1e2e", "#cdd6f4"), ("#002b36", "#93a1a1"), ("#fdf6e3", "#586e75"), ("#282a36", "#f8f8f2")])
        p = Page(rng, name, 900, ground=ground, ink=ink, size=rng.choice([14, 15, 16, 17]), pad=rng.choice([14, 20]), font=rng.choice(["Cascadia Mono", "Consolas", "MS Gothic", "BIZ UDGothic"]))
        p.css.append(f"body{{font-family:'{p.font}','MS Gothic',monospace}}.l{{white-space:pre;line-height:1.5}}.no{{display:inline-block;width:2.4em;text-align:right;margin-right:1.2em;opacity:0.55}}.g{{color:{rng.choice(['#7ee787', '#f9e2af', '#89b4fa', '#b58900', '#50fa7b'])}}}")
        out = []
        if editor:
            for n, line in enumerate(rng.choice(w.CODE)):
                lead = len(line) - len(line.lstrip())
                out.append(f'<div class="l">{span(p, str(n + 1), "number", "no")}{" " * lead}{span(p, line.strip(), "code")}</div>')
        else:
            for line in rng.choice(w.TERMINALS):
                prompt = line.startswith(("$", ">", "PS ", "C:\\"))
                lead = len(line) - len(line.lstrip())
                out.append(f'<div class="l">{" " * lead}{span(p, line.strip(), "code", "g" if prompt else "")}</div>')
        p.body += out
        p.truth["features"] = {"sub": "editor" if editor else "terminal"}
    elif form == "mixed":
        kinds = ["text", "other"]
        lines = rng.choice(w.MIXED)
        ground, ink, accent = rng.choice([("#ffffff", "#212121", "#00695c"), ("#0d47a1", "#ffffff", "#ffeb3b"), ("#fff8e1", "#3e2723", "#bf360c"), ("#eceff1", "#263238", "#1565c0")])
        p = Page(rng, name, rng.choice([520, 600]), ground=ground, ink=ink, size=18, pad=rng.choice([22, 30]), font=rng.choice(GOTHIC[:3]))
        p.css.append(f"#root{{width:{p.width}px;{'text-align:center;' if rng.random() < 0.6 else ''}border-top:10px solid {accent}}}.j{{font-size:{rng.choice([28, 32, 36])}px;font-weight:700;line-height:1.4}}.e{{font-size:20px;font-family:'Segoe UI','Arial',sans-serif}}.z{{font-size:20px;font-family:'Microsoft YaHei','SimSun',sans-serif}}.k{{font-size:20px;font-family:'Malgun Gothic',sans-serif}}.w{{margin-top:12px;font-size:17px;color:{accent}}}")
        out = [f'<div class="j">{span(p, lines[0], "title")}</div>', f'<div class="e" lang="en">{span(p, lines[1], "line")}</div>', f'<div class="z" lang="zh-CN">{span(p, lines[2], "line")}</div>', f'<div class="k" lang="ko">{span(p, lines[3], "line")}</div>']
        if rng.random() < 0.6:
            out.append(f'<div class="w">{span(p, rng.choice(w.WIDE), "line")}</div>')
        p.body += out
        p.small = 17
    else:
        kinds = ["text", "other"]
        head, lines = rng.choice(w.SIGNS)
        face = rng.choice(["h2gyo", "h2kai", "h2kyo", "h2pop", "Segoe Print"])
        ground = rng.choice(["#fff59d", "#ffe0b2", "#f8bbd0", "#dcedc8", "#ffffff"])
        lined = ground == "#ffffff"
        p = Page(rng, name, rng.choice([380, 440, 500]), ground=ground, ink=rng.choice(["#1a1a1a", "#1a237e", "#3e2723"]), size=rng.choice([20, 22, 24]), pad=rng.choice([22, 28]), font=face)
        p.css.append(f"#root{{width:{p.width}px;line-height:2;" + ("background-image:repeating-linear-gradient(transparent 0 calc(2em - 1px),#90caf9 calc(2em - 1px) 2em);" if lined else "") + "}.h{font-size:130%;line-height:" + ("2em" if lined else "1.6") + "}")
        if lined:
            p.css.append(".h{font-size:100%;font-weight:700}")
        p.body += [f'<div class="h">{span(p, head, "title")}</div>'] + [f"<div>{span(p, line, 'line')}</div>" for line in lines]
        if rng.random() < 0.5:
            extra = rng.choice([s for s in w.JP if len(s) < 30])
            p.body.append(f"<div>{span(p, extra, 'para')}</div>")
    p.truth = {"category": "text", "kind": kinds, "features": {**p.truth.get("features", {}), "form": form, "maker": "chrome"}}
    return p


# ---------------------------------------------------------------------------
# Marked words and boxes ticked by pen
# ---------------------------------------------------------------------------

PEN = r"""
const root = document.getElementById('root');
function layer(z) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg'), r = root.getBoundingClientRect();
  s.setAttribute('width', r.width); s.setAttribute('height', r.height);
  s.style.cssText = 'position:absolute;left:0;top:0;pointer-events:none;z-index:' + z;
  root.appendChild(s); return s;
}
function at(el) { const a = el.getBoundingClientRect(), r = root.getBoundingClientRect(); return {x: a.left - r.left, y: a.top - r.top, w: a.width, h: a.height}; }
const under = layer(-1), over = layer(2), below = rough.svg(under), above = rough.svg(over);
let n = 0;
document.querySelectorAll('[data-pen]').forEach(el => {
  const q = at(el), c = el.dataset.c, seed = SEED + (n++) * 17 + 1, kind = el.dataset.pen, wide = +el.dataset.w || 2.5;
  if (kind === 'hl') under.appendChild(below.polygon([[q.x - 3, q.y + 2], [q.x + q.w + 4, q.y], [q.x + q.w + 2, q.y + q.h - 1], [q.x - 4, q.y + q.h + 1]], {fill: c, fillStyle: 'solid', stroke: c, strokeWidth: 1, roughness: 1.6, seed}));
  if (kind === 'strike') over.appendChild(above.line(q.x - 4, q.y + q.h * 0.56, q.x + q.w + 4, q.y + q.h * 0.5, {stroke: c, strokeWidth: wide, roughness: 1.3, seed}));
  if (kind === 'under') over.appendChild(above.line(q.x - 3, q.y + q.h + 1, q.x + q.w + 3, q.y + q.h, {stroke: c, strokeWidth: wide, roughness: 1.3, seed}));
  if (kind === 'tick') over.appendChild(above.linearPath([[q.x + q.w * 0.12, q.y + q.h * 0.5], [q.x + q.w * 0.42, q.y + q.h * 0.86], [q.x + q.w * 1.12, q.y - q.h * 0.18]], {stroke: c, strokeWidth: wide, roughness: 1.1, seed}));
  if (kind === 'cross') { over.appendChild(above.line(q.x + 1, q.y + 1, q.x + q.w - 1, q.y + q.h - 1, {stroke: c, strokeWidth: wide, roughness: 1.1, seed})); over.appendChild(above.line(q.x + q.w - 1, q.y + 1, q.x + 1, q.y + q.h - 1, {stroke: c, strokeWidth: wide, roughness: 1.1, seed: seed + 5})); }
  if (kind === 'scribble') over.appendChild(above.rectangle(q.x + 2, q.y + 2, q.w - 4, q.h - 4, {fill: c, fillStyle: 'zigzag', hachureGap: 3, fillWeight: wide * 0.7, stroke: 'none', roughness: 1.2, seed}));
  if (kind === 'dot') over.appendChild(above.circle(q.x + q.w / 2, q.y + q.h / 2, q.w * 0.62, {fill: c, fillStyle: 'solid', stroke: c, strokeWidth: 1, roughness: 0.9, seed}));
});
"""


def seed_of(name):
    return sum(ord(ch) * (n + 1) for n, ch in enumerate(name)) % 9000 + 1


def chrome_emphasis(rng, name):
    serif = rng.random() < 0.35
    p = Page(rng, name, rng.choice([420, 480, 560, 640]), size=rng.choice([15, 16, 18, 20]), font=rng.choice(MINCHO) if serif else None)
    p.css.append(f"#root{{width:{p.width}px}}h3{{font-size:120%;margin:0 0 10px}}p{{margin:0 0 14px;line-height:1.9}}.e{{white-space:nowrap}}")
    colours = ["C2185B", "00838F", "EF6C00", "2E7D32", "283593", "D50000"]
    grounds = ["FFEE58", "FFCC80", "A5D6A7", "81D4FA", "F48FB1", "CE93D8", "E6EE9C"]
    pens = ["#d32f2f", "#c62828", "#1a237e", "#e53935"]
    found, styles = [], []
    if rng.random() < 0.5:
        head = rng.choice(w.HEADS)
        p.body.append(f"<h3>{span(p, head, 'heading')}</h3>")
    for before, word, after in rng.sample(w.MARKED, rng.randrange(3, 7)):
        style = rng.choice(["wavy", "marker", "pen-highlight", "pen-strike", "double-strike", "pen-underline", "color", "plain", "bold"])
        lead = ""
        if rng.random() < 0.4:
            lead = rng.choice(w.EN if ord(before[0]) < 128 else w.JP) + (" " if ord(before[0]) < 128 else "")
        item = {"text": word}
        if style == "wavy":
            item["underline"] = True
            inner = f'<span class="e" style="text-decoration:underline wavy {rng.choice(pens)};text-underline-offset:0.25em"{p.reg(item)}>{E(word)}</span>'
        elif style == "marker":
            item["highlight"] = rng.choice(grounds)
            inner = f'<span class="e" style="background:linear-gradient(transparent {rng.choice([45, 55, 60])}%,#{item["highlight"]} 0)"{p.reg(item)}>{E(word)}</span>'
        elif style == "pen-highlight":
            item["highlight"] = rng.choice(grounds)
            inner = f'<span class="e" data-pen="hl" data-c="#{item["highlight"]}"{p.reg(item)}>{E(word)}</span>'
        elif style == "pen-strike":
            item["strike"] = True
            inner = f'<span class="e" data-pen="strike" data-c="{rng.choice(pens)}" data-w="{rng.choice([2, 2.5, 3])}"{p.reg(item)}>{E(word)}</span>'
        elif style == "double-strike":
            item["strike"] = True
            inner = f'<span class="e" style="text-decoration:line-through double {rng.choice(pens)}"{p.reg(item)}>{E(word)}</span>'
        elif style == "pen-underline":
            item["underline"] = True
            inner = f'<span class="e" data-pen="under" data-c="{rng.choice(pens)}" data-w="{rng.choice([2, 2.5, 3])}"{p.reg(item)}>{E(word)}</span>'
        elif style == "color":
            item["color"] = rng.choice(colours)
            inner = f'<span class="e" style="color:#{item["color"]};font-weight:{rng.choice([400, 700])}"{p.reg(item)}>{E(word)}</span>'
        elif style == "bold":
            inner = f'<b class="e">{E(word)}</b>'
        else:
            inner = E(word)
        if "<span" in inner:
            found.append(item)
            styles.append(style)
        whole = lead + before + word + after
        p.body.append(f"<p><span{p.t(whole, 'para')}>{E(lead + before)}{inner}{E(after)}</span></p>")
    p.libs = ["rough"]
    p.script = f"const SEED = {seed_of(name)};" + PEN
    p.pool = "colour"
    p.truth = {"category": "emphasis", "kind": ["text"], "emphasis": found, "features": {"maker": "chrome", "styles": sorted(set(styles))}}
    return p


def chrome_marks(rng, name):
    serif = rng.random() < 0.4
    p = Page(rng, name, rng.choice([460, 540, 620]), size=rng.choice([16, 17, 18, 20]), font=rng.choice(MINCHO) if serif else None, ground=rng.choice(["#ffffff", "#ffffff", "#fbf7ee", "#f4f6f8"]))
    pen = rng.choice(["#1a237e", "#111111", "#c62828", "#0d47a1"])
    wide = rng.choice([2, 2.5, 3])
    tick = rng.choice(["tick", "tick", "cross", "scribble"])
    ring = rng.choice(["dot", "dot", "tick"])
    edge = rng.choice(["1.5px solid #333", "1px solid #000", "2px solid #555"])
    p.css.append(f"h3{{font-size:120%;margin:0 0 12px}}.it{{margin:0 0 12px}}.gr{{margin:8px 0 12px}}.gr .q{{display:inline-block;min-width:7em}}.gr .c{{margin-right:20px;white-space:nowrap}}.bx{{display:inline-block;box-sizing:border-box;width:1.15em;height:1.15em;border:{edge};margin-right:0.5em;vertical-align:-0.22em}}.bx.o{{border-radius:50%}}")
    found = []

    def mark(kind, checked, text):
        item = {"kind": kind, "checked": checked, "text": text}
        found.append(item)
        drawn = f' data-pen="{tick if kind == "checkbox" else ring}" data-c="{pen}" data-w="{wide}"' if checked else ""
        return f'<span class="bx{" o" if kind == "radio" else ""}"{drawn}{p.reg(item)}></span>'

    title = rng.choice(w.LIST_TITLES)
    p.body.append(f"<h3>{span(p, title, 'heading')}</h3>")
    for text in rng.sample(w.CHECKS, rng.randrange(3, 7)):
        p.body.append(f'<div class="it">{mark("checkbox", rng.random() < 0.55, text)}{span(p, text, "para")}</div>')
    for group, choices in rng.sample(w.CHOICES, rng.randrange(0, 3)):
        on = rng.randrange(len(choices))
        line = f'<div class="gr"><span class="q">{span(p, group, "label")}</span>'
        for n, choice in enumerate(choices):
            line += f'<span class="c">{mark("radio", n == on, choice)}{span(p, choice, "para")}</span>'
        p.body.append(line + "</div>")
    p.libs = ["rough"]
    p.script = f"const SEED = {seed_of(name)};" + PEN
    p.truth = {"category": "marks", "kind": ["text"], "marks": found, "features": {"form": "pen-" + tick, "maker": "chrome"}}
    return p


# ---------------------------------------------------------------------------
# Diagrams of mermaid
# ---------------------------------------------------------------------------

MERMAID_READ = r"""
const hex = c => { const m = /rgba?\((\d+),\s*(\d+),\s*(\d+)(?:,\s*([\d.]+))?/.exec(c); if (!m || m[4] === '0') return null; return [m[1], m[2], m[3]].map(v => (+v).toString(16).padStart(2, '0')).join('').toUpperCase(); };
const rootBox = document.getElementById('root').getBoundingClientRect();
const rel = r => [r.left - rootBox.left, r.top - rootBox.top, r.width, r.height];
const nodes = {}, clusters = {}, labels = [];
document.querySelectorAll('#root svg g.node').forEach(g => {
  const shape = g.querySelector(':scope > rect, :scope > polygon, :scope > circle, :scope > path, :scope > ellipse, :scope > g > rect, :scope > g > path') || g;
  nodes[g.id] = {box: rel(shape.getBoundingClientRect()), fill: hex(getComputedStyle(shape).fill), tag: shape.tagName};
});
document.querySelectorAll('#root svg g.cluster').forEach(g => { const shape = g.querySelector('rect') || g; clusters[g.id] = {box: rel(shape.getBoundingClientRect()), fill: hex(getComputedStyle(shape).fill)}; });
document.querySelectorAll('#root svg g.edgeLabel').forEach(g => { const text = g.textContent.trim(); if (text) labels.push({text, box: rel((g.querySelector('span, text') || g).getBoundingClientRect())}); });
window.__extra = {nodes, clusters, labels};
"""
SHAPES = {"rect": ('["', '"]', "rect"), "round": ('("', '")', "roundRect"), "stadium": ('(["', '"])', "roundRect"), "cylinder": ('[("', '")]', "can"), "circle": ('(("', '"))', "ellipse"), "rhombus": ('{"', '"}', "diamond"), "hexagon": ('{{"', '"}}', "hexagon"), "lean": ('[/"', '"/]', "parallelogram")}
LINKS = {"to": "-->", "none": "---", "both": "<-->", "dotted": "-.->", "thick": "==>"}
MERMAID_THEMES = [("default", "#ffffff"), ("default", "#ffffff"), ("neutral", "#ffffff"), ("forest", "#ffffff"), ("base", "#ffffff"), ("base", "#fdfaf3"), ("dark", "#1f2020")]


def mermaid_page(rng, name, code, theme, ground, variables, curve, font):
    p = Page(rng, name, 1500, ground=ground, pad=rng.choice([10, 16, 24]), font=font, size=16, dsf=rng.choice([1, 1, 1.25, 1.5]))
    config = {"startOnLoad": False, "theme": theme, "themeVariables": {**variables, "fontFamily": f"'{font}', 'Yu Gothic UI', sans-serif", "fontSize": "16px"}, "securityLevel": "loose", "deterministicIds": True, "flowchart": {"curve": curve, "htmlLabels": True, "useMaxWidth": False}, "state": {"useMaxWidth": False}}
    p.body.append('<div id="m"></div>')
    p.libs = ["mermaid"]
    p.script = f"mermaid.initialize({json.dumps(config, ensure_ascii=False)}); const out = await mermaid.render('g', {json.dumps(code, ensure_ascii=False)}); document.getElementById('m').innerHTML = out.svg; await document.fonts.ready; await new Promise(r => requestAnimationFrame(r));" + MERMAID_READ
    p.pool = "diagram"
    return p


def mermaid_after(prefix, shapes, connectors, frames, features, ground):
    """Fills the places and the fills of the shapes from what mermaid drew."""

    def after(report, truth, px):
        extra = report["extra"]
        out, texts = [], []
        ground_hex = ground.lstrip("#").upper()
        for key, title in frames:
            found = extra["clusters"][key]
            item = {"geometry": "rect", "text": title, "box": px(found["box"])}
            if found["fill"] and found["fill"] != ground_hex:
                item["fill"] = found["fill"]
            out.append(item)
            texts.append({"text": title, "role": "shape", "box": list(item["box"])})
        for key, s in shapes.items():
            found = next(v for k, v in extra["nodes"].items() if k.startswith(f"{prefix}-{key}-"))
            item = {"geometry": s["geometry"], "text": s["text"], "box": px(found["box"])}
            if found["fill"] and found["fill"] != ground_hex:
                item["fill"] = found["fill"]
            if s.get("inside"):
                item["inside"] = s["inside"]
            out.append(item)
            texts.append({"text": s["text"], "role": "shape", "box": list(item["box"])})
        for label in extra["labels"]:
            texts.append({"text": label["text"], "role": "connector", "box": px(label["box"])})
        wanted = sorted(c["text"] for c in connectors if c.get("text"))
        assert wanted == sorted(label["text"] for label in extra["labels"]), (wanted, extra["labels"])
        truth.update(category="diagram", kind=["diagram"], shapes=out, connectors=connectors, texts=texts, features=features)

    return after


def mermaid_flow(rng, name):
    field = rng.choice(list(w.FLOWS))
    count = rng.randrange(4, 8)
    names = rng.sample(w.FLOWS[field], count)
    latin = field == "en"
    direction = rng.choice(["LR", "LR", "TB", "TB", "RL"])
    decide = rng.randrange(1, count - 1) if rng.random() < 0.6 else None
    forms = []
    for n in range(count):
        if n == decide:
            forms.append("rhombus")
        elif n in (0, count - 1):
            forms.append(rng.choice(["stadium", "stadium", "round", "circle" if len(names[n]) <= 3 else "stadium"]))
        else:
            forms.append(rng.choice(["rect", "rect", "rect", "round", "hexagon", "lean", "cylinder"]))
    if decide is not None:
        names[decide] = rng.choice([d for d in w.DECISIONS if (ord(d[0]) < 128) == latin] or w.DECISIONS)
    shapes = {f"n{n}": {"geometry": SHAPES[forms[n]][2], "text": names[n], "form": forms[n]} for n in range(count)}
    connectors, lines = [], []

    def link(a, b, kind="to", text=None):
        arrow = {"dotted": "to", "thick": "to"}.get(kind, kind)
        item = {"from": names[a], "to": names[b], "arrow": arrow}
        if text:
            item["text"] = text
        connectors.append(item)
        lines.append(f"  n{a} {LINKS[kind]}" + (f'|"{text}"|' if text else "") + f" n{b}")

    yes, no = rng.choice([pair for pair in w.EDGE_WORDS if (ord(pair[0][0]) < 128) == latin] or w.EDGE_WORDS)
    plain = rng.choice(["to", "to", "to", "thick"])
    for n in range(count - 1):
        if n == decide:
            link(n, n + 1, "to", yes)
        else:
            link(n, n + 1, rng.choice([plain, plain, plain, "dotted"]), rng.choice(w.LINK_WORDS) if not latin and rng.random() < 0.12 else None)
    if decide is not None:
        # The other way out of the decision: back to an earlier step, or past the next one.
        if decide + 2 < count and rng.random() < 0.5:
            link(decide, decide + 2, "to", no)
        else:
            link(decide, rng.randrange(0, decide), "to", no)
    elif count >= 5 and rng.random() < 0.5:
        link(count - 1, 0, rng.choice(["dotted", "to", "both"]))
    if rng.random() < 0.2:
        a = rng.randrange(0, count - 2)
        if not any({c["from"], c["to"]} == {names[a], names[a + 2]} for c in connectors):
            link(a, a + 2, "none")
    frames = []
    code = [f"flowchart {direction}"]
    cut = rng.randrange(2, count - 1) if count >= 5 and rng.random() < 0.45 else None
    titles = rng.choice([f for f in w.FRAMES if (ord(f[0][0]) < 128) == latin])[:2]

    def declare(n):
        open_, close, _ = SHAPES[forms[n]]
        return f"    n{n}{open_}{names[n]}{close}"

    if cut:
        for g, members in enumerate((range(0, cut), range(cut, count))):
            code.append(f'  subgraph g{g} ["{titles[g]}"]')
            code += [declare(n) for n in members]
            code.append("  end")
            frames.append((f"g{g}", titles[g]))
            for n in members:
                shapes[f"n{n}"]["inside"] = titles[g]
    else:
        code += [declare(n) for n in range(count)]
    code += lines
    theme, ground = rng.choice(MERMAID_THEMES)
    variables = {}
    if theme == "base":
        variables = {"primaryColor": rng.choice(["#ffe0b2", "#c8e6c9", "#bbdefb", "#f8bbd0", "#fff9c4", "#d1c4e9"]), "primaryBorderColor": rng.choice(["#5d4037", "#1b5e20", "#0d47a1", "#333333"]), "lineColor": rng.choice(["#333333", "#5d4037", "#01579b"])}
    if rng.random() < 0.3 and theme != "dark":
        tint = rng.choice(["#ffcdd2", "#b2dfdb", "#ffe082", "#cfd8dc"])
        code.append(f"  style n{rng.randrange(count)} fill:{tint},stroke:#444")
    curve = rng.choice(["basis", "basis", "linear", "stepAfter", "cardinal", "monotoneX"])
    font = rng.choice(GOTHIC[:4])
    p = mermaid_page(rng, name, "\n".join(code), theme, ground, variables, curve, font)
    features = {"template": "flow", "maker": "mermaid", "direction": direction, "theme": theme, "curve": curve, "frames": bool(cut)}
    p.after = mermaid_after("flowchart", shapes, connectors, frames, features, ground)
    return p


def mermaid_state(rng, name):
    states = rng.choice(w.STATES)
    states = states[: rng.randrange(3, len(states) + 1)]
    latin = ord(states[0][0]) < 128
    events = [e for e in w.STATE_EVENTS if (ord(e[0]) < 128) == latin]
    direction = rng.choice(["LR", "TB"])
    shapes = {f"s{n}": {"geometry": "roundRect", "text": text} for n, text in enumerate(states)}
    connectors, lines, used = [], [], set()

    def link(a, b):
        if (a, b) in used:
            return
        used.add((a, b))
        text = rng.choice(events)
        connectors.append({"from": states[a], "to": states[b], "arrow": "to", "text": text})
        lines.append(f"  s{a} --> s{b}: {text}")

    for n in range(len(states) - 1):
        link(n, n + 1)
    link(len(states) - 1, 0)
    if rng.random() < 0.7:
        loop = rng.randrange(len(states))
        link(loop, loop)
    if rng.random() < 0.5:
        a = rng.randrange(1, len(states))
        link(a, a - 1)
    code = ["stateDiagram-v2", f"  direction {direction}"] + [f'  state "{text}" as s{n}' for n, text in enumerate(states)] + lines
    theme, ground = rng.choice([t for t in MERMAID_THEMES if t[0] != "base"])
    p = mermaid_page(rng, name, "\n".join(code), theme, ground, {}, "basis", rng.choice(GOTHIC[:4]))
    features = {"template": "state", "maker": "mermaid", "direction": direction, "theme": theme, "self_loop": any(c["from"] == c["to"] for c in connectors)}
    p.after = mermaid_after("state", shapes, connectors, [], features, ground)
    return p


# ---------------------------------------------------------------------------
# Diagrams drawn as if by hand (rough.js)
# ---------------------------------------------------------------------------

ROUGH_DRAW = r"""
const svg = document.getElementById('s'), rc = rough.svg(svg);
let n = 0;
const opt = more => Object.assign({roughness: SPEC.roughness, bowing: SPEC.bowing, stroke: SPEC.ink, strokeWidth: SPEC.weight, seed: SPEC.seed + (n++) * 13}, more || {});
for (const s of SPEC.shapes) {
  const [x, y, w, h] = s.box, fill = s.fill ? {fill: s.fill, fillStyle: s.fillStyle, hachureGap: 5, fillWeight: 1} : {};
  if (s.geometry === 'rect') svg.appendChild(rc.rectangle(x, y, w, h, opt(fill)));
  else if (s.geometry === 'ellipse') svg.appendChild(rc.ellipse(x + w / 2, y + h / 2, w, h, opt(fill)));
  else svg.appendChild(rc.polygon([[x + w / 2, y], [x + w, y + h / 2], [x + w / 2, y + h], [x, y + h / 2]], opt(fill)));
}
for (const c of SPEC.connectors) {
  const [a, b] = c.points;
  let dx = b[0] - a[0], dy = b[1] - a[1];
  if (c.bend) {
    const m = [(a[0] + b[0]) / 2 - dy * c.bend, (a[1] + b[1]) / 2 + dx * c.bend];
    svg.appendChild(rc.curve([a, m, b], opt({roughness: Math.min(1, SPEC.roughness)})));
    dx = b[0] - m[0]; dy = b[1] - m[1];
  } else svg.appendChild(rc.line(a[0], a[1], b[0], b[1], opt()));
  const heads = c.arrow === 'to' ? [[b, dx, dy]] : c.arrow === 'both' ? [[b, dx, dy], [a, -(b[0] - a[0]), -(b[1] - a[1])]] : [];
  for (const [tip, vx, vy] of heads) {
    const len = Math.hypot(vx, vy), ux = vx / len, uy = vy / len, size = 13;
    for (const side of [1, -1]) svg.appendChild(rc.line(tip[0], tip[1], tip[0] - ux * size + side * uy * size * 0.5, tip[1] - uy * size - side * ux * size * 0.5, opt({roughness: 0.6})));
  }
}
"""
PASTEL = ["#ffe0b2", "#c8e6c9", "#bbdefb", "#f8bbd0", "#fff59d", "#d1c4e9", "#b2ebf2"]


def border(shape, point):
    """Where the line from the middle of a shape to `point` leaves it."""
    x, y, width, height = shape["box"]
    cx, cy, a, b = x + width / 2, y + height / 2, width / 2, height / 2
    dx, dy = point[0] - cx, point[1] - cy
    if shape["geometry"] == "ellipse":
        k = 1 / math.sqrt((dx / a) ** 2 + (dy / b) ** 2)
    elif shape["geometry"] == "diamond":
        k = 1 / (abs(dx) / a + abs(dy) / b)
    else:
        k = min(a / abs(dx) if dx else 1e9, b / abs(dy) if dy else 1e9)
    return [cx + dx * k, cy + dy * k]


def middle(shape):
    x, y, width, height = shape["box"]
    return [x + width / 2, y + height / 2]


def rough_diagram(rng, name, template):
    font = rng.choice(["h2kyo", "h2maru", "h2gyo", "Segoe Print", "Yu Gothic UI"])
    size = rng.choice([17, 18, 20])
    fill_style = rng.choice(["none", "hachure", "solid", "solid", "cross-hatch"])
    shapes, connectors, labels = [], [], []

    def node(geometry, cx, cy, width, height, text):
        s = {"geometry": geometry, "text": text, "box": [cx - width / 2, cy - height / 2, width, height]}
        if fill_style != "none":
            s["fill"], s["fillStyle"] = rng.choice(PASTEL), fill_style
        shapes.append(s)
        return s

    def link(a, b, arrow, text=None, bend=0):
        line = {"points": [border(a, middle(b)), border(b, middle(a))], "arrow": arrow, "from": a["text"], "to": b["text"], "bend": bend}
        if text:
            (ax, ay), (bx, by) = line["points"]
            line["text"] = text
            labels.append((text, (ax + bx) / 2 + (0 if abs(ax - bx) > abs(ay - by) else 26), (ay + by) / 2 - (18 if abs(ax - bx) > abs(ay - by) else 0)))
        connectors.append(line)

    if template == "flow":
        field = rng.choice([f for f in w.FLOWS])
        latin = field == "en"
        count = rng.randrange(4, 7)
        names = rng.sample(w.FLOWS[field], count + 1)
        width, height, gap = (132 if latin else max(len(x) for x in names) * size + 36), rng.choice([52, 60]), rng.choice([64, 80])
        per_row = count if count <= 4 else (count + 1) // 2
        decide = rng.randrange(1, count - 1) if rng.random() < 0.6 else None
        steps = []
        for n in range(count):
            row, col = divmod(n, per_row)
            if row % 2:
                col = per_row - 1 - col
            cx, cy = 40 + width / 2 + col * (width + gap), 40 + height / 2 + row * (height + rng.choice([84, 84, 96]))
            if n == decide:
                text = rng.choice([d for d in w.DECISIONS if (ord(d[0]) < 128) == latin])
                steps.append(node("diamond", cx, cy, width + 10, height + 30, text))
            else:
                steps.append(node(rng.choice(["ellipse", "rect"]) if n in (0, count - 1) else "rect", cx, cy, width, height, names[n]))
        yes, no = rng.choice([pair for pair in w.EDGE_WORDS if (ord(pair[0][0]) < 128) == latin])
        for n in range(count - 1):
            link(steps[n], steps[n + 1], "to", yes if n == decide else None)
        rows = (count - 1) // per_row + 1
        if decide is not None and decide // per_row == rows - 1:
            # The other way out of the decision leads to a step of its own, under it.
            x, y, _, h = steps[decide]["box"]
            extra = node("rect", x + (width + 10) / 2, y + h + 70 + height / 2, width, height, names[count])
            link(steps[decide], extra, "to", no)
        canvas = (40 + per_row * (width + gap) - gap + 40, max(s["box"][1] + s["box"][3] for s in shapes) + 40)
    else:
        centre_text, branches, leaves = rng.choice(w.MINDS)
        branches = rng.sample(branches, rng.randrange(3, len(branches) + 1))
        leaves = list(leaves)
        rng.shuffle(leaves)
        latin = ord(centre_text[0]) < 128
        unit = size * (0.62 if latin else 1.0)
        cx, cy = 520, 350
        hub = node("ellipse", cx, cy, len(centre_text) * unit + 70, 76, centre_text)
        start = rng.uniform(0, 2 * math.pi)
        for n, text in enumerate(branches):
            angle = start + 2 * math.pi * n / len(branches)
            b = node("rect", cx + 235 * math.cos(angle), cy + 150 * math.sin(angle), len(text) * unit + 40, 46, text)
            link(hub, b, "none", bend=rng.choice([0, 0.12, -0.12]))
            twigs = [leaves.pop() for _ in range(rng.randrange(1, 3))] if len(branches) <= 4 else [leaves.pop()]
            for k, twig in enumerate(twigs):
                turn = angle + (0 if len(twigs) == 1 else (-0.24 if k == 0 else 0.24))
                leaf = node("ellipse", cx + 440 * math.cos(turn), cy + 285 * math.sin(turn), len(twig) * unit + 44, 44, twig)
                link(b, leaf, "none", bend=rng.choice([0, 0.1, -0.1]))
        left = min(s["box"][0] for s in shapes) - 30
        top = min(s["box"][1] for s in shapes) - 30
        for s in shapes:
            s["box"][0] -= left
            s["box"][1] -= top
        for c in connectors:
            c["points"] = [[x - left, y - top] for x, y in c["points"]]
        canvas = (max(s["box"][0] + s["box"][2] for s in shapes) + 30, max(s["box"][1] + s["box"][3] for s in shapes) + 30)
    ground = rng.choice(["#ffffff", "#ffffff", "#fdfbf3", "#f5f7fa"])
    ink = rng.choice(["#222222", "#1a237e", "#37474f", "#4e342e"])
    p = Page(rng, name, math.ceil(canvas[0]) + 20, ground=ground, ink=ink, size=size, pad=0, font=font, dsf=rng.choice([1, 1, 1.25, 1.5]))
    p.css.append(f"#root{{width:{math.ceil(canvas[0])}px;height:{math.ceil(canvas[1])}px}}svg{{position:absolute;left:0;top:0}}.tx{{position:absolute;display:flex;align-items:center;justify-content:center;white-space:nowrap;line-height:1.2}}.lb{{position:absolute;transform:translate(-50%,-50%);white-space:nowrap;font-size:90%;background:{ground};padding:0 3px;line-height:1.2}}")
    p.body.append(f'<svg id="s" width="{math.ceil(canvas[0])}" height="{math.ceil(canvas[1])}"></svg>')
    truth_shapes, texts = [], []
    for s in shapes:
        x, y, width, height = s["box"]
        item = {"geometry": s["geometry"], "text": s["text"]}
        if s.get("fillStyle") == "solid":
            item["fill"] = s["fill"].lstrip("#").upper()
        truth_shapes.append(item)
        p.items.append(item)  # its place is that of the frame the page lays its text in
        p.body.append(f'<div class="tx" style="left:{x}px;top:{y}px;width:{width}px;height:{height}px" data-i="{len(p.items) - 1}"><span{p.t(s["text"], "shape")}>{E(s["text"])}</span></div>')
    for text, x, y in labels:
        p.body.append(f'<div class="lb" style="left:{x}px;top:{y}px"><span{p.t(text, "connector")}>{E(text)}</span></div>')
    spec = {"shapes": shapes, "connectors": connectors, "roughness": rng.choice([0.8, 1.2, 1.6, 2.0]), "bowing": rng.choice([0.5, 1, 2]), "ink": ink, "weight": rng.choice([1.5, 2, 2.5]), "seed": seed_of(name)}
    p.libs = ["rough"]
    p.script = f"const SPEC = {json.dumps(spec, ensure_ascii=False)};" + ROUGH_DRAW
    p.pool = "diagram"
    lines = []
    for c in connectors:
        item = {"from": c["from"], "to": c["to"], "arrow": c["arrow"]}
        if c.get("text"):
            item["text"] = c["text"]
        lines.append(item)
    p.truth = {"category": "diagram", "kind": ["diagram"], "shapes": truth_shapes, "connectors": lines, "features": {"template": "hand-" + template, "maker": "rough", "fill": fill_style}}
    return p


# ---------------------------------------------------------------------------
# Charts of Chart.js and ECharts
# ---------------------------------------------------------------------------

PALETTES = [
    ["#e15759", "#4e79a7", "#f28e2b", "#59a14f", "#b07aa1", "#9c755f"], ["#0072b2", "#e69f00", "#009e73", "#cc79a7", "#d55e00", "#56b4e9"],
    ["#5470c6", "#91cc75", "#fac858", "#ee6666", "#73c0de", "#9a60b4"], ["#c23531", "#2f4554", "#61a0a8", "#d48265", "#91c7ae", "#ca8622"],
    ["#ff6384", "#36a2eb", "#ffce56", "#4bc0c0", "#9966ff", "#ff9f40"], ["#7b1fa2", "#00897b", "#f4511e", "#3949ab", "#c0ca33", "#6d4c41"],
]
DARKS = ["#1f2430", "#111827", "#263238", "#20232a"]


def rgb(text):
    text = text.lstrip("#")
    return tuple(int(text[i : i + 2], 16) for i in (0, 2, 4))


def apart(colours, ground, least):
    values = [rgb(c) for c in colours] + [rgb(ground)]
    return all(max(abs(a - b) for a, b in zip(values[i], values[j])) > least for i in range(len(values)) for j in range(i))


def pick_colours(rng, count, ground):
    """Colours of one palette that differ clearly from each other and from the ground."""
    for attempt in range(400):
        colours = rng.sample(rng.choice(PALETTES), count)
        if apart(colours, ground, 70 if attempt < 200 else 50):
            return colours
    raise ValueError("no colours apart")


def chart_data(rng, form):
    cats = rng.choice(w.CHART_CATS)
    cats = cats[: rng.randrange(3, len(cats) + 1)]
    count = {"bar": 1, "grouped": rng.randrange(2, 4), "stacked": rng.randrange(2, 5), "stacked100": rng.randrange(2, 4), "hbar": rng.randrange(1, 3), "line": rng.randrange(1, 4), "many": rng.randrange(4, 7), "combo": rng.randrange(2, 4)}[form]
    names = rng.choice([s for s in w.CHART_SERIES if len(s) >= count])[:count]
    kinds = ["line"] * count if form in ("line", "many") else ["bar"] * (count - 1) + ["line"] if form == "combo" else ["bar"] * count
    scale = rng.choice([1, 1, 10, 100, 1000])
    base = rng.choice([0, 0, 2, 6]) * scale * 10 if form in ("line", "many") else 0
    values = [[base + rng.randrange(3, 100) * scale for _ in cats] for _ in range(count)]
    if form == "stacked100":
        shares = [[rng.randrange(8, 60) for _ in range(count)] for _ in cats]
        values = [[0] * len(cats) for _ in range(count)]
        for c, column in enumerate(shares):
            whole = [round(100 * v / sum(column)) for v in column]
            whole[0] += 100 - sum(whole)
            for s in range(count):
                values[s][c] = whole[s]
    return cats, names, kinds, values


def chart_truth(form, cats, names, kinds, values, colours, legend, axis):
    series = []
    for s, name in enumerate(names):
        item = {"type": kinds[s], "color": colours[s].lstrip("#").upper(), "values": list(values[s])}
        if legend:
            item["name"] = name
        series.append(item)
    chart = {"type": "combo" if form == "combo" else "line" if form in ("line", "many") else "bar", "categories": list(cats), "series": series, "axis": [round(float(axis[0]), 6), round(float(axis[1]), 6)]}
    if form == "hbar":
        chart["horizontal"] = True
    if form in ("stacked", "stacked100"):
        chart["stacked"] = True
    return chart


def drawn_texts(report, px, key="canvas"):
    return [{"text": item["text"], "role": "label", "box": px(item["box"])} for item in report[key]]


def check_drawn(name, texts, wanted):
    drawn = {t["text"] for t in texts}
    missing = [x for x in wanted if x not in drawn]
    if missing:
        print(f"{name}: not drawn as recorded: {missing}")


def chartjs_chart(rng, name, form):
    cats, names, kinds, values = chart_data(rng, form)
    dark = rng.random() < 0.3
    ground = rng.choice(DARKS) if dark else rng.choice(["#ffffff", "#ffffff", "#fafafa", "#f6f1e7"])
    ink, grid = ("#e5e7eb", "rgba(255,255,255,0.14)") if dark else ("#444444", "rgba(0,0,0,0.12)")
    colours = pick_colours(rng, len(names), ground)
    horizontal = form == "hbar"
    stacked = form in ("stacked", "stacked100")
    legend = len(names) > 1 or rng.random() < 0.3
    labelled = form in ("bar", "grouped", "hbar") and rng.random() < 0.4
    gridless = rng.random() < 0.25
    rounded = rng.choice([0, 0, 4, 8, 14])
    title = rng.choice(w.CHART_TITLES) if rng.random() < 0.75 else None
    size = rng.choice([13, 14, 15, 16])
    font = rng.choice(GOTHIC[:4])
    datasets = []
    for s, label in enumerate(names):
        data = {"label": label, "data": values[s], "backgroundColor": colours[s], "borderColor": colours[s]}
        if kinds[s] == "line":
            data.update(type="line", tension=rng.choice([0, 0, 0.35, 0.45]), borderWidth=rng.choice([2, 3]), pointRadius=rng.choice([0, 3, 4, 5]), pointStyle=rng.choice(["circle", "rect", "triangle"]), fill=False, order=0)
        else:
            data.update(type="bar", borderRadius=rounded, borderWidth=0, order=1)
            if not stacked and len(names) == 1:
                data["barPercentage"] = rng.choice([0.5, 0.7, 0.9])
        datasets.append(data)
    value_axis = {"stacked": stacked, "grid": {"display": not gridless, "color": grid}, "ticks": {"color": ink}, "border": {"display": rng.random() < 0.6, "color": ink}}
    if form == "stacked100":
        value_axis.update(max=100, min=0)
        value_axis["ticks"]["callback"] = "@@percent@@"
    if rng.random() < 0.35:
        value_axis["title"] = {"display": True, "text": rng.choice(w.CHART_UNITS), "color": ink}
    cat_axis = {"stacked": stacked, "grid": {"display": False}, "ticks": {"color": ink, "autoSkip": False, "maxRotation": 0}, "border": {"color": ink}}
    options = {
        "responsive": False, "animation": False, "indexAxis": "y" if horizontal else "x", "layout": {"padding": {"top": 22 if labelled else 6, "right": 44 if labelled and horizontal else 12, "left": 6, "bottom": 6}},
        "plugins": {"legend": {"display": legend, "position": rng.choice(["top", "top", "bottom", "right"]), "labels": {"color": ink}}, "title": {"display": bool(title), "text": title or "", "color": ink, "font": {"size": size + rng.choice([3, 5])}}, "tooltip": {"enabled": False}},
        "scales": {"x": value_axis if horizontal else cat_axis, "y": cat_axis if horizontal else value_axis},
    }
    plugins = ""
    if labelled:
        options["plugins"]["datalabels"] = {"anchor": "end", "align": "end", "offset": 2, "color": ink, "font": {"size": size - 1}, "formatter": "@@comma@@"}
        plugins = ", plugins: [ChartDataLabels]"
    width, height = rng.choice([(640, 400), (720, 420), (560, 380), (800, 440)])
    config = json.dumps({"data": {"labels": cats, "datasets": datasets}, "options": options}, ensure_ascii=False)
    config = config.replace('"@@percent@@"', "(v) => v + '%'").replace('"@@comma@@"', "(v) => v.toLocaleString('en-US')")
    p = Page(rng, name, width + 40, ground=ground, ink=ink, size=size, pad=rng.choice([8, 14]), font=font, dsf=rng.choice([1, 1, 1.25, 1.5]))
    p.body.append(f'<canvas id="c" width="{width}" height="{height}" style="width:{width}px;height:{height}px;display:block"></canvas>')
    p.libs = ["chartjs"] + (["datalabels"] if labelled else [])
    p.script = (
        f"Chart.defaults.font.family = {json.dumps(font)} + ', \"Yu Gothic UI\", sans-serif'; Chart.defaults.font.size = {size}; Chart.defaults.color = '{ink}';"
        f"const config = {config}; const chart = new Chart(document.getElementById('c'), Object.assign({{type: 'bar'{plugins}}}, config));"
        f"window.__canvasTexts.length = 0; chart.draw(); const s = chart.scales['{'x' if horizontal else 'y'}']; window.__extra = {{axis: [s.min, s.max]}};"
    )
    p.pool = "colour"
    p.small = size - 1

    def after(report, truth, px):
        texts = drawn_texts(report, px)
        check_drawn(name, texts, list(cats) + ([title] if title else []) + (list(names) if legend else []))
        chart = chart_truth(form, cats, names, kinds, values, colours, legend, report["extra"]["axis"])
        features = {"form": form, "series": len(names), "legend": legend, "maker": "chartjs", "dark": dark, "data_labels": labelled, "gridless": gridless, "rounded": rounded, "from_zero": abs(chart["axis"][0]) < 1e-9}
        truth.update(category="chart", kind=["chart"], chart=chart, texts=texts, features=features)

    p.after = after
    return p


ECHARTS_RUN = r"""
const el = document.getElementById('c');
const chart = echarts.init(el, null, {renderer: RENDERER});
const done = new Promise(r => chart.on('finished', r));
chart.setOption(OPTION);
await done;
window.__svgTexts = RENDERER === 'svg';
const extra = {};
if (VALUE_AXIS) { const axis = chart.getModel().getComponent(VALUE_AXIS, 0).axis; extra.axis = axis.scale.getExtent(); }
window.__extra = extra;
"""


def echarts_page(rng, name, option, renderer, value_axis, ground, ink, size, font, width, height):
    p = Page(rng, name, width + 40, ground=ground, ink=ink, size=size, pad=rng.choice([0, 8, 14]), font=font, dsf=rng.choice([1, 1, 1.25, 1.5]))
    p.body.append(f'<div id="c" style="width:{width}px;height:{height}px"></div>')
    p.libs = ["echarts"]
    p.script = f"const RENDERER = '{renderer}', VALUE_AXIS = {json.dumps(value_axis)}, OPTION = {json.dumps(option, ensure_ascii=False)};" + ECHARTS_RUN
    p.pool = "colour"
    p.small = size - 1
    return p


def echarts_base(rng):
    dark = rng.random() < 0.3
    ground = rng.choice(DARKS + ["#100c2a"]) if dark else rng.choice(["#ffffff", "#ffffff", "#fbfbfb", "#f3f6fa"])
    ink = "#dfe3ea" if dark else "#3c3c3c"
    size = rng.choice([13, 14, 15, 16])
    font = rng.choice(GOTHIC[:4])
    return dark, ground, ink, size, font


def echarts_chart(rng, name, form):
    cats, names, kinds, values = chart_data(rng, form)
    dark, ground, ink, size, font = echarts_base(rng)
    colours = pick_colours(rng, len(names), ground)
    horizontal = form == "hbar"
    stacked = form in ("stacked", "stacked100")
    legend = len(names) > 1 or rng.random() < 0.3
    labelled = form in ("bar", "grouped", "hbar") and rng.random() < 0.45
    gridless = rng.random() < 0.25
    rounded = rng.choice([0, 0, 5, 10])
    title = rng.choice(w.CHART_TITLES) if rng.random() < 0.75 else None
    inverse = horizontal and rng.random() < 0.5
    smooth = rng.random() < 0.5
    series = []
    for s, label in enumerate(names):
        if kinds[s] == "line":
            item = {"type": "line", "name": label, "data": values[s], "smooth": smooth, "symbol": rng.choice(["circle", "rect", "triangle", "none", "emptyCircle"]), "symbolSize": rng.choice([6, 8, 10]), "lineStyle": {"width": rng.choice([2, 3])}}
            if form == "combo":
                item["z"] = 5
        else:
            item = {"type": "bar", "name": label, "data": values[s], "itemStyle": {"borderRadius": rounded if not stacked else 0}}
            if stacked:
                item["stack"] = "all"
            if labelled:
                item["label"] = {"show": True, "position": "right" if horizontal else "top", "color": ink, "fontSize": size - 1}
        series.append(item)
    cat_axis = {"type": "category", "data": cats, "axisLabel": {"interval": 0, "color": ink, "fontSize": size}, "axisLine": {"lineStyle": {"color": ink}}, "axisTick": {"alignWithLabel": True}}
    if inverse:
        cat_axis["inverse"] = True
    value_axis = {"type": "value", "axisLabel": {"color": ink, "fontSize": size}, "splitLine": {"show": not gridless, "lineStyle": {"type": rng.choice(["solid", "dashed", "dotted"]), "color": "rgba(128,128,128,0.35)"}}, "axisLine": {"show": rng.random() < 0.5, "lineStyle": {"color": ink}}}
    if form == "stacked100":
        value_axis.update(max=100, axisLabel={"color": ink, "fontSize": size, "formatter": "{value}%"})
    if form in ("line", "many") and rng.random() < 0.5:
        value_axis["scale"] = True
    named = not horizontal and rng.random() < 0.35
    if named:
        value_axis.update(name=rng.choice(w.CHART_UNITS), nameTextStyle={"color": ink, "fontSize": size})
    width, height = rng.choice([(640, 400), (720, 430), (580, 390), (820, 450)])
    option = {
        "animation": False, "backgroundColor": ground, "color": colours, "textStyle": {"fontFamily": f"{font}, 'Yu Gothic UI', sans-serif", "fontSize": size},
        "grid": {"left": 18, "right": 46 if horizontal else 24, "top": (74 if title and legend else 52 if title or legend else 34) + (26 if named else 0), "bottom": 16, "containLabel": True},
        "xAxis": value_axis if horizontal else cat_axis, "yAxis": cat_axis if horizontal else value_axis, "series": series,
    }
    if title:
        option["title"] = {"text": title, "left": rng.choice(["center", "left"]), "top": 6, "textStyle": {"color": ink, "fontSize": size + rng.choice([3, 5]), "fontFamily": f"{font}, 'Yu Gothic UI', sans-serif"}}
    if legend:
        option["legend"] = {"show": True, "top": 38 if title else 6, "textStyle": {"color": ink, "fontSize": size}, "icon": rng.choice(["rect", "roundRect", "circle"]) if form not in ("line", "many", "combo") else None}
        if option["legend"]["icon"] is None:
            del option["legend"]["icon"]
    renderer = rng.choice(["canvas", "canvas", "svg"])
    p = echarts_page(rng, name, option, renderer, "xAxis" if horizontal else "yAxis", ground, ink, size, font, width, height)

    def after(report, truth, px):
        texts = drawn_texts(report, px, "svg" if renderer == "svg" else "canvas")
        check_drawn(name, texts, list(cats) + ([title] if title else []) + (list(names) if legend else []))
        order, numbers = list(cats), [list(v) for v in values]
        if horizontal and not inverse:
            # The first item of an upright axis is the lowest: the record lists them from the top.
            order, numbers = order[::-1], [v[::-1] for v in numbers]
        chart = chart_truth(form, order, names, kinds, numbers, colours, legend, report["extra"]["axis"])
        features = {"form": form, "series": len(names), "legend": legend, "maker": "echarts", "dark": dark, "data_labels": labelled, "gridless": gridless, "renderer": renderer, "smooth": smooth and "line" in kinds, "from_zero": abs(chart["axis"][0]) < 1e-9}
        truth.update(category="chart", kind=["chart"], chart=chart, texts=texts, features=features)

    p.after = after
    return p


GRAPHIC_FORMS = ["doughnut", "gauge", "treemap", "heatmap", "candlestick", "negative", "dual"]


def echarts_graphic(rng, name, form):
    """Graphs whose values are not read as a chart's: no chart is recorded."""
    dark, ground, ink, size, font = echarts_base(rng)
    colours = rng.choice(PALETTES)
    text = {"color": ink, "fontSize": size}
    title = rng.choice(w.CHART_TITLES)
    option = {"animation": False, "backgroundColor": ground, "color": colours, "textStyle": {"fontFamily": f"{font}, 'Yu Gothic UI', sans-serif", "fontSize": size}, "title": {"text": title, "left": "center", "top": 6, "textStyle": {"color": ink, "fontSize": size + 4}}}
    kinds, value_axis = ["other"], None
    axis_line = {"lineStyle": {"color": ink}}
    if form == "doughnut":
        cats = rng.choice(w.PIE_NAMES)
        option["series"] = [{"type": "pie", "radius": [rng.choice(["38%", "45%"]), "68%"], "center": ["50%", "56%"], "data": [{"name": c, "value": rng.randrange(8, 60)} for c in cats], "label": {"color": ink, "fontSize": size, "formatter": rng.choice(["{b}", "{b} {d}%"])}}]
    elif form == "gauge":
        label, unit = rng.choice(w.GAUGES)
        option["series"] = [{"type": "gauge", "min": 0, "max": 100, "splitNumber": 5, "center": ["50%", "60%"], "radius": "72%", "progress": {"show": rng.random() < 0.5}, "axisLabel": {"color": ink, "fontSize": size}, "detail": {"formatter": "{value}" + unit, "color": ink, "fontSize": size + 12, "valueAnimation": False}, "title": {"color": ink, "fontSize": size + 1}, "data": [{"value": rng.randrange(12, 96), "name": label}]}]
    elif form == "treemap":
        cats = rng.choice(w.TREES)
        option["series"] = [{"type": "treemap", "top": 46, "left": 10, "right": 10, "bottom": 10, "roam": False, "nodeClick": False, "breadcrumb": {"show": False}, "label": {"show": True, "formatter": "{b}", "fontSize": size + 1}, "data": [{"name": c, "value": rng.randrange(14, 60)} for c in cats]}]
    elif form == "heatmap":
        kinds = ["other", "chart", "table"]
        xs = rng.choice([w.WEEKDAYS, w.MONTHS[:6], ["6時", "9時", "12時", "15時", "18時"]])
        ys = rng.sample(rng.choice([w.SECTIONS, w.CROPS, w.GENRES]), rng.randrange(3, 6))
        option.update(grid={"left": 16, "right": 20, "top": 50, "bottom": 14, "containLabel": True}, xAxis={"type": "category", "data": xs, "axisLabel": text, "axisLine": axis_line, "splitArea": {"show": True}}, yAxis={"type": "category", "data": ys, "axisLabel": text, "axisLine": axis_line},
                      visualMap={"show": False, "min": 0, "max": 99, "inRange": {"color": rng.choice([["#fff5eb", "#d94801"], ["#f7fbff", "#08519c"], ["#f7fcf5", "#238b45"]])}},
                      series=[{"type": "heatmap", "data": [[x, y, rng.randrange(0, 100)] for x in range(len(xs)) for y in range(len(ys))], "label": {"show": True, "fontSize": size}}])
    elif form == "candlestick":
        kinds = ["other", "chart"]
        month = rng.randrange(1, 13)
        days = [f"{month}/{d}" for d in range(1, 29, 3)][: rng.randrange(6, 10)]
        price, rows = rng.randrange(200, 900), []
        for _ in days:
            close = price + rng.randrange(-60, 70)
            rows.append([price, close, min(price, close) - rng.randrange(5, 40), max(price, close) + rng.randrange(5, 40)])
            price = close
        option.update(grid={"left": 16, "right": 20, "top": 50, "bottom": 14, "containLabel": True}, xAxis={"type": "category", "data": days, "axisLabel": text, "axisLine": axis_line}, yAxis={"type": "value", "scale": True, "axisLabel": text}, series=[{"type": "candlestick", "data": rows}])
    elif form == "negative":
        kinds = ["other", "chart"]
        cats = rng.choice(w.CHART_CATS)
        cats = cats[: rng.randrange(4, len(cats) + 1)]
        values = [rng.randrange(-80, 90) for _ in cats]
        values[rng.randrange(len(values))] = -rng.randrange(20, 80)
        option.update(grid={"left": 16, "right": 20, "top": 50, "bottom": 14, "containLabel": True}, xAxis={"type": "category", "data": cats, "axisLabel": {**text, "interval": 0}, "axisLine": axis_line}, yAxis={"type": "value", "axisLabel": text},
                      series=[{"type": "bar", "data": [{"value": v, "itemStyle": {"color": colours[0] if v >= 0 else colours[1]}} for v in values], "label": {"show": rng.random() < 0.5, "position": "top", "color": ink}}])
    else:
        # A second axis of its own scale for the line: the record of a chart has one axis only.
        kinds = ["chart", "other"]
        cats = rng.choice(w.CHART_CATS)
        cats = cats[: rng.randrange(4, len(cats) + 1)]
        names = rng.choice([s for s in w.CHART_SERIES if len(s) == 2])
        option.update(grid={"left": 16, "right": 16, "top": 76, "bottom": 14, "containLabel": True}, legend={"top": 38, "textStyle": text}, xAxis={"type": "category", "data": cats, "axisLabel": {**text, "interval": 0}, "axisLine": axis_line},
                      yAxis=[{"type": "value", "axisLabel": text, "name": rng.choice(w.CHART_UNITS), "nameTextStyle": text}, {"type": "value", "axisLabel": {**text, "formatter": "{value}%"}, "splitLine": {"show": False}, "max": 100, "min": 0}],
                      series=[{"type": "bar", "name": names[0], "data": [rng.randrange(20, 900) for _ in cats]}, {"type": "line", "name": names[1], "yAxisIndex": 1, "data": [rng.randrange(10, 98) for _ in cats], "smooth": rng.random() < 0.5}])
    width, height = rng.choice([(600, 400), (560, 420), (680, 430)])
    p = echarts_page(rng, name, option, "canvas", value_axis, ground, ink, size, font, width, height)
    p.pool = "clean"

    def after(report, truth, px):
        texts = drawn_texts(report, px)
        check_drawn(name, texts, [title])
        truth.update(category="graphic", kind=kinds, texts=texts, features={"form": form, "maker": "echarts", "dark": dark})

    p.after = after
    return p
