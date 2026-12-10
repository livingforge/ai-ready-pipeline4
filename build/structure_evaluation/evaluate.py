"""Compares what arp4 extracted of a corpus with the corpus' records.

    python build/structure_evaluation/evaluate.py CORPUS RUN [--out REPORT_DIR]

reads CORPUS/{pdf,pictures}/truth/ID.json and the project RUN that
run_arp.py made, and writes REPORT_DIR/report.json (every measure for every
group), REPORT_DIR/report.md and REPORT_DIR/cases.jsonl (a line a case).

Every measure is a pair [number that were right, number there were]. Texts
are compared after NFKC with white space removed. See the protocol beside
the corpus for what each measure counts.
"""

import argparse
import json
import math
import re
import sys
import unicodedata
from collections import Counter, defaultdict
from pathlib import Path

import numpy as np
import yaml

sys.path.insert(0, str(Path(__file__).parent))
from corpus_common import covered, norm  # noqa: E402


# ---------------------------------------------------------------------------
# Texts
# ---------------------------------------------------------------------------


def edit(a, b, substring=False):
    """The edit distance from `a` to `b`, or to the nearest part of `b`."""
    if not a:
        return 0
    if not b:
        return len(a)
    bb = np.frombuffer(b.encode("utf-32-le"), dtype=np.uint32)
    n = len(bb)
    idx = np.arange(n + 1)
    prev = np.zeros(n + 1, dtype=np.int64) if substring else idx.astype(np.int64)
    for i, ch in enumerate(a, 1):
        cur = np.empty(n + 1, dtype=np.int64)
        cur[0] = i
        cur[1:] = np.minimum(prev[:-1] + (bb != ord(ch)), prev[1:] + 1)
        prev = np.minimum.accumulate(cur - idx) + idx
    return int(prev.min() if substring else prev[-1])


def sim(a, b):
    a, b = norm(a), norm(b)
    if not a and not b:
        return 1.0
    return 1 - edit(a, b) / max(len(a), len(b))


def partial(needle, hay):
    """How much of `needle` stands somewhere in `hay` (1 is all of it)."""
    needle = norm(needle)
    if not needle:
        return 1.0
    return max(0.0, 1 - edit(needle, hay, substring=True) / len(needle))


# Signs drawn alike: each with those it may stand for.
ALIKE = {"\u2212": "\uff0d-\u2010", "\u2010": "-\uff0d", "\u30fb": "\uff65", "\u223c": "\u301c\uff5e", "\u301c": "\uff5e"}


def other_code(ch, written):
    """Whether `ch`, which was not written, is a character drawn like one
    that was: a radical (the blocks of radicals hold no letter a text is
    written with), a compatibility form of a written character, or a sign
    drawn like a written one."""
    if 0x2E80 <= ord(ch) <= 0x2FDF:
        return True
    plain = unicodedata.normalize("NFKC", ch)
    if plain != ch and all(k in written for k in plain):
        return True
    return any(k in written for k in ALIKE.get(ch, ""))


def address(text):
    letters, digits = re.fullmatch(r"([A-Z]+)(\d+)", text).groups()
    column = 0
    for ch in letters:
        column = column * 26 + ord(ch) - 64
    return int(digits) - 1, column - 1


def span(text):
    first, _, last = text.partition(":")
    r0, c0 = address(first)
    r1, c1 = address(last or first)
    return r0, c0, r1, c1


# ---------------------------------------------------------------------------
# Tables
# ---------------------------------------------------------------------------


def read_tables(sheet, key, page=0):
    """The tables of a sheet (a PDF page, or the layout OCR gives): each
    with its grid of texts and its merges from its own corner, and the
    cells outside tables in reading order."""
    cells = {address(c["address"]): c.get(key) or "" for c in sheet["cells"]}
    cells = {k: v if isinstance(v, str) else str(v) for k, v in cells.items()}
    merges = [span(m) for m in sheet.get("merges", [])]
    tables, inside = [], set()
    for n, t in enumerate(sheet.get("tables", [])):
        r0, c0, r1, c1 = span(t["range"])
        grid = [[cells.get((r, c), "") for c in range(c0, c1 + 1)] for r in range(r0, r1 + 1)]
        inside |= {(r, c) for r in range(r0, r1 + 1) for c in range(c0, c1 + 1)}
        own = sorted([a - r0, b - c0, c - a + 1, d - b + 1] for a, b, c, d in merges if r0 <= a and c <= r1 and c0 <= b and d <= c1)
        tables.append({"page": page, "order": n, "origin": (r0, c0), "grid": grid, "merges": own, "parts": 1, "header_rows": t.get("header_rows")})
    for t in tables:
        t["last"] = t["order"] == len(tables) - 1
    outside = [cells[k] for k in sorted(cells) if k not in inside]
    every = [cells[k] for k in sorted(cells)]
    return tables, outside, every


def chains(tables, header_rows, columns=1):
    """Tables that continue over pages, joined: the last table of a page
    with the first of the next when both have as many columns. A heading
    repeated at the top of the next page is left out. On a page set in
    columns a table goes on at the top of the next column, so there the
    next table of the same page is joined too."""
    out = []
    for first in tables:
        chain, grid, merges = [first], [row[:] for row in first["grid"]], [m[:] for m in first["merges"]]
        while True:
            last = chain[-1]
            following = [t for t in tables if t["page"] == last["page"] + 1 and t["order"] == 0 and len(t["grid"][0]) == len(grid[0])]
            if not last["last"]:
                following = [t for t in tables if columns > 1 and t["page"] == last["page"] and t["order"] == last["order"] + 1 and len(t["grid"][0]) == len(grid[0])]
            if not following:
                break
            rows = following[0]["grid"]
            skip = header_rows if header_rows and [[norm(c) for c in r] for r in rows[:header_rows]] == [[norm(c) for c in r] for r in grid[:header_rows]] else 0
            merges += [[m[0] - skip + len(grid), m[1], m[2], m[3]] for m in following[0]["merges"] if m[0] >= skip]
            grid += rows[skip:]
            chain.append(following[0])
            out.append({**first, "grid": [r[:] for r in grid], "merges": sorted(merges), "parts": len(chain), "members": [id(t) for t in chain]})
    return out


def relations(grid):
    """The neighbours of each cell with text: the next one with text to
    its right and under it."""
    out = Counter()
    rows, cols = len(grid), len(grid[0])
    for r in range(rows):
        seen = [(c, norm(grid[r][c])) for c in range(cols) if norm(grid[r][c])]
        out.update((a, b, "h") for (_, a), (_, b) in zip(seen, seen[1:]))
    for c in range(cols):
        seen = [norm(grid[r][c]) for r in range(rows) if norm(grid[r][c])]
        out.update((a, b, "v") for a, b in zip(seen, seen[1:]))
    return out


def likeness(truth, found, fuzzy):
    a = [norm(c) for row in truth["grid"] for c in row if norm(c)]
    b = [norm(c) for row in found["grid"] for c in row if norm(c)]
    if fuzzy:
        return sim("".join(a), "".join(b))
    both = sum((Counter(a) & Counter(b)).values())
    return both / max(1, len(a) + len(b) - both)


def match_tables(truths, founds, fuzzy, columns=1):
    """Each table of the record with the table found that is most like it
    (at least half alike), each found table used once. A table found in
    parts over pages (or the columns of a page) is compared joined."""
    candidates = list(founds)
    for t in truths:
        candidates += [c for c in chains(founds, t["header_rows"], columns) if c not in candidates]
    scores = sorted(((likeness(t, f, fuzzy), ti, fi) for ti, t in enumerate(truths) for fi, f in enumerate(candidates)), reverse=True)
    pairs, used_t, used_f = {}, set(), set()
    for score, ti, fi in scores:
        members = set(candidates[fi].get("members", [id(candidates[fi])]))
        if score < 0.5 or ti in used_t or members & used_f:
            continue
        pairs[ti] = candidates[fi]
        used_t.add(ti)
        used_f |= members
    spare = sum(1 for f in founds if id(f) not in used_f)
    return pairs, spare


def table_measures(truth, found, fuzzy):
    """How a found table compares with the one recorded."""
    m = {}
    tg, fg = truth["grid"], found["grid"]
    same_size = len(tg) == len(fg) and len(tg[0]) == len(fg[0])
    m["size"] = [int(same_size), 1]
    tm, fm = {tuple(x) for x in truth["merges"]}, {tuple(x) for x in found["merges"]}
    # A page that shows its merged cells no way (no ruling about them, no
    # span in its tags) does not settle them: `unjudged` names "merges".
    judged = "merges" not in truth.get("unjudged", [])
    if judged:
        m["merge_r"] = [len(tm & fm), len(tm)]
        m["merge_p"] = [len(tm & fm), len(fm)]
    else:
        tm = fm = set()
    ta, fa = relations(tg), relations(fg)
    both = sum((ta & fa).values())
    m["adjacent_r"] = [both, sum(ta.values())]
    m["adjacent_p"] = [both, sum(fa.values())]
    if same_size:
        hidden = covered(truth)
        places = [(r, c) for r in range(len(tg)) for c in range(len(tg[0])) if (r, c) not in hidden]
        right = sum(norm(tg[r][c]) == norm(fg[r][c]) for r, c in places)
        filled = all(bool(norm(tg[r][c])) == bool(norm(fg[r][c])) for r, c in places)
        m["cells"] = [right, len(places)]
        m["structure"] = [int(filled and tm == fm), 1]
        m["exact"] = [int(right == len(places) and tm == fm), 1]
        if fuzzy:
            with_text = [(r, c) for r, c in places if norm(tg[r][c])]
            m["cell_chars"] = [round(sum(sim(tg[r][c], fg[r][c]) * len(norm(tg[r][c])) for r, c in with_text), 2), sum(len(norm(tg[r][c])) for r, c in with_text)]
    else:
        m["structure"] = [0, 1]
        m["exact"] = [0, 1]
    return m


def header_cells(table):
    """Of the recorded table: the cells heading columns, the cells naming
    records, and for each value the cells heading its column."""
    grid, rows, keys = table["grid"], table["header_rows"], table["key_cols"]
    hidden = covered(table)
    owner = {}
    for r, c, rs, cs in table["merges"]:
        for i in range(rs):
            for j in range(cs):
                owner[r + i, c + j] = (r, c)
    column = {(r, c) for r in range(rows) for c in range(len(grid[0])) if (r, c) not in hidden and grid[r][c]}
    row = None
    if keys is not None:
        row = {(r, c) for r in range(rows, len(grid)) for c in range(keys) if (r, c) not in hidden and grid[r][c]}
        # A column of names that come twice does not tell the records apart:
        # whether it heads the rows is not recorded (the pool of names the
        # corpus draws from is smaller than its longest tables).
        named = [grid[r][keys - 1] for r in range(rows, len(grid)) if grid[r][keys - 1] and (r, keys - 1) not in hidden and grid[r][0] != "合計"]
        if table["kind"] != "rowgroup" and len(set(named)) < len(named):
            row = None
    links = {}
    for r in range(rows, len(grid)):
        for c in range(keys or 0, len(grid[0])):
            if (r, c) in hidden or not grid[r][c] or (r, c) in (row or ()):
                continue
            links[r, c] = {owner.get((h, c), (h, c)) for h in range(rows)} & column
    return column, row, links


# ---------------------------------------------------------------------------
# PDF documents
# ---------------------------------------------------------------------------


def structure_of(path):
    """The roles and headings the structure view gives each cell, by sheet
    name and place, and the texts each table lists as its descriptions."""
    if not path.exists():
        return None
    view = yaml.load(path.read_text(encoding="utf-8"), Loader=getattr(yaml, "CSafeLoader", yaml.SafeLoader))
    cells, by_id, elements = {}, {}, {}
    for element in view.get("elements", []):
        elements[element["id"]] = element
        for cell in element.get("cells", []):
            place = (element["sheet"], address(cell["address"]))
            cells[place] = (cell.get("role"), cell.get("headers", []), element["id"])
            by_id[cell["id"]] = place
    return {"cells": cells, "ids": by_id, "elements": elements}


def plain(text):
    """A text as it is written: NFKC, the spaces within a line as one."""
    return "\n".join(" ".join(line.split()) for line in unicodedata.normalize("NFKC", text or "").strip().split("\n"))


def evaluate_pdf(truth, extraction, structure):
    m, notes, remarks = {}, [], []
    fuzzy = truth["producer"] == "scan"
    founds, outside, every = [], [], []
    sheets = []
    if fuzzy:
        for asset in extraction.get("assets", []):
            layout = (asset.get("ocr") or {}).get("layout")
            if layout:
                sheets.append((layout, "text", None))
    else:
        sheets = [(sheet, "value", sheet["name"]) for sheet in extraction["sheets"]]
    for page, (sheet, key, name) in enumerate(sheets):
        tables, out, all_ = read_tables(sheet, key, page)
        for t in tables:
            t["sheet"] = name
        founds += tables
        outside += out
        every += all_
    # -- texts -----------------------------------------------------------
    stream, starts = "", []
    for text in every:
        starts.append(len(stream))
        stream += norm(text)
    outside_stream = "".join(norm(t) for t in outside)
    # A paragraph that runs on over a page has the header and the page
    # number of the pages between its parts: the text without them too.
    title = norm(next((item["text"] for item in truth["texts"] if item["role"] == "title"), ""))
    seen_title = False
    body = ""
    # A record may name what stands at the head and the foot of its pages
    # itself (`furniture`: patterns of the text without spaces).
    furniture = [re.compile(pattern) for pattern in truth.get("furniture", [])]
    for text in every:
        cell = norm(text)
        if re.fullmatch(r"-\d+-", cell) or (cell == title and seen_title) or any(pattern.fullmatch(cell) for pattern in furniture):
            continue
        seen_title |= cell == title
        body += cell
    single = {norm(t) for t in every}
    places = []
    for item in truth["texts"]:
        want, role = norm(item["text"]), item["role"]
        if fuzzy:
            score = partial(want, stream)
            m.setdefault("text_chars", [0, 0])
            m["text_chars"][0] += score * len(want)
            m["text_chars"][1] += len(want)
            found = score >= 0.8
        else:
            # A short text ("記", "以上") also stands inside the words of others: where
            # it is found after the text before it, that place is the one taken.
            at = stream.find(want, places[-1] + 1) if places and not item.get("unordered") else -1
            if at < 0:
                at = stream.find(want)
            found = at >= 0 or (truth["features"].get("furniture") and want in body)
            if at >= 0 and not item.get("unordered"):
                # Texts set side by side, and notes at the foot of a page, are read in no recorded order.
                places.append(at)
            if role in ("title", "heading", "para", "list", "line"):
                m.setdefault("text_outside_tables", [0, 0])
                m["text_outside_tables"][0] += int(want in outside_stream)
                m["text_outside_tables"][1] += 1
            if role in ("para", "list"):
                m.setdefault(f"{role}_one_cell", [0, 0])
                # A list item may be read with the sign or number set before it.
                marked = role == "list" and any(cell.endswith(want) and len(cell) - len(want) <= 5 for cell in single)
                m[f"{role}_one_cell"][0] += int(want in single or marked)
                m[f"{role}_one_cell"][1] += 1
            if role == "para" and want in single:
                # The paragraph as its cell writes it: its lines joined
                # without a break, with the spaces it was written with.
                wrote = [plain(text) for text in every if norm(text) == want]
                m.setdefault("para_unbroken", [0, 0])
                m["para_unbroken"][0] += int(any("\n" not in text for text in wrote))
                m["para_unbroken"][1] += 1
                m.setdefault("para_spaces", [0, 0])
                m["para_spaces"][0] += int(plain(item["text"]) in wrote)
                m["para_spaces"][1] += 1
        for name in ("text_found", f"text_found.{role}"):
            m.setdefault(name, [0, 0])
            m[name][0] += int(found)
            m[name][1] += 1
        if not found:
            notes.append(f"text not found ({role}): {item['text'][:30]}")
    if len(places) > 1:
        m["text_order"] = [sum(a < b for a, b in zip(places, places[1:])), len(places) - 1]
        m["text_order_all"] = [int(all(a < b for a, b in zip(places, places[1:]))), 1]
    if fuzzy and "text_chars" in m:
        m["text_chars"][0] = round(m["text_chars"][0], 2)
    if not fuzzy:
        # Letters that look as written but are other characters (a radical
        # for an ideograph, a ligature): the comparison above takes them
        # for the same, a search of the extraction does not.
        written = set("".join(item["text"] for item in truth["texts"]))
        written |= {ch for t in truth["tables"] for row in t["grid"] for cell in row for ch in cell}
        written |= {ch for f in truth.get("figures", []) for item in f["shapes"] + f["connectors"] for ch in item.get("text", "")}
        # What a document shows besides its recorded texts (the head of its pages, a watermark).
        written |= set(truth.get("also_written", ""))
        odd = Counter(ch for text in every for ch in text if ch not in written and other_code(ch, written))
        m["same_codes"] = [int(not odd), 1]
        if odd:
            shown = " ".join(f"{ch}(U+{ord(ch):04X})×{n}" for ch, n in odd.most_common(8))
            notes.append(f"見た目が同じで文字コードが違う字 {sum(odd.values())} 字: {shown}")
        for name, label in (("para_one_cell", "段落"), ("list_one_cell", "箇条書きの項目")):
            split = m.get(name)
            if split and split[0] < split[1]:
                remarks.append(f"{label}が行ごとのセルに分かれている（{split[1] - split[0]}/{split[1]}）")
        for name, label in (("para_unbroken", "段落の途中に改行が残っている"), ("para_spaces", "段落の空白が原文と違う")):
            odd = m.get(name)
            if odd and odd[0] < odd[1]:
                remarks.append(f"{label}（{odd[1] - odd[0]}/{odd[1]} 段落）")
        # The cells of the tables as they are written: a text wrapped in its
        # cell without a line break.
        wrote = {}
        for text in every:
            wrote.setdefault(norm(text), []).append(text)
        long = [cell for t in truth["tables"] for row in t["grid"] for cell in row if len(cell) >= 12 and "\n" not in cell and norm(cell) in wrote]
        if long:
            m["cell_unbroken"] = [sum(any("\n" not in text for text in wrote[norm(cell)]) for cell in long), len(long)]
            if m["cell_unbroken"][0] < m["cell_unbroken"][1]:
                remarks.append(f"表のセルの文章の途中に改行が残っている（{m['cell_unbroken'][1] - m['cell_unbroken'][0]}/{m['cell_unbroken'][1]} セル）")
        # Texts of their own that one cell holds together: lines joined
        # that are not of one paragraph.
        wants = [norm(item["text"]) for item in truth["texts"]]
        joined, held_together = [], set()
        for text in every:
            cell = norm(text)
            held = [i for i, want in enumerate(wants) if want and want in cell]
            held = [i for i in held if not any(i != j and wants[i] != wants[j] and wants[i] in wants[j] for j in held)]
            if len({wants[i] for i in held}) > 1:
                joined.append(" ＋ ".join(f"「{truth['texts'][i]['text'][:14]}」" for i in held[:3]))
                held_together.update(held)
        shown_ = [i for i, want in enumerate(wants) if want in stream]
        m["texts_apart"] = [sum(i not in held_together for i in shown_), len(shown_)]
        if joined:
            notes.append(f"別々の文章が1つのセルに連結されている（{len(joined)} セル）: {' / '.join(joined[:3])}")
    # -- tables ----------------------------------------------------------
    pairs, spare = match_tables(truth["tables"], founds, fuzzy, truth["features"].get("columns", 1))
    m["table_r"] = [len(pairs), len(truth["tables"])]
    m["table_p"] = [len(pairs), len(pairs) + spare]
    if truth["tables"] or founds:
        m["tables_all"] = [int(len(pairs) == len(truth["tables"]) and not spare), 1]
    for ti, t in enumerate(truth["tables"]):
        if ti not in pairs:
            notes.append(f"table {ti} ({t['kind']}) not found")
            continue
        found = pairs[ti]
        for name, value in table_measures(t, found, fuzzy).items():
            m.setdefault(name, [0, 0])
            m[name][0] += value[0]
            m[name][1] += value[1]
            m.setdefault(f"{name}@{t['kind']}", [0, 0])
            m[f"{name}@{t['kind']}"][0] += value[0]
            m[f"{name}@{t['kind']}"][1] += value[1]
        if not table_measures(t, found, fuzzy)["exact"][0]:
            notes.append(f"table {ti} ({t['kind']}) {len(t['grid'])}x{len(t['grid'][0])} read as {len(found['grid'])}x{len(found['grid'][0])}, {found['parts']} part(s)")
        same_size = len(t["grid"]) == len(found["grid"]) and len(t["grid"][0]) == len(found["grid"][0])
        if fuzzy:
            if t["header_rows"] and found.get("header_rows") is not None:
                m.setdefault("ocr_header_rows", [0, 0])
                m["ocr_header_rows"][0] += int(found["header_rows"] == t["header_rows"])
                m["ocr_header_rows"][1] += 1
            continue
        if structure is None or not same_size or found["parts"] != 1:
            continue
        # -- headings, as the structure view reads them ------------------
        r0, c0 = found["origin"]
        column, row, links = header_cells(t)
        read = {(r, c): structure["cells"].get((found["sheet"], (r0 + r, c0 + c))) for r in range(len(t["grid"])) for c in range(len(t["grid"][0]))}
        got_column = {k for k, v in read.items() if v and v[0] == "column_header"}
        got_row = {k for k, v in read.items() if v and v[0] == "row_header"}
        # `unjudged` names the measures the record does not settle for this table.
        unjudged = t.get("unjudged", [])
        for name, ok in (("column_headers", got_column == column), ("row_headers", got_row == row if row is not None else None)):
            if ok is None or name in unjudged:
                continue
            for key in (name, f"{name}@{t['kind']}"):
                m.setdefault(key, [0, 0])
                m[key][0] += int(ok)
                m[key][1] += 1
            if not ok:
                notes.append(f"table {ti} ({t['kind']}) {name} differ")
        right = 0
        for place, want in links.items():
            got = set()
            for ref in (read.get(place) or (None, [], None))[1]:
                where = structure["ids"].get(ref)
                if where and where[0] == found["sheet"]:
                    rel = (where[1][0] - r0, where[1][1] - c0)
                    if rel in got_column:
                        got.add(rel)
            right += int(got == want)
        if links and "header_links" not in unjudged:
            for key in ("header_links", f"header_links@{t['kind']}"):
                m.setdefault(key, [0, 0])
                m[key][0] += right
                m[key][1] += len(links)
        # -- the title above and the note under ---------------------------
        element = (read.get((0, 0)) or read.get(next(iter(column), (0, 0))) or (None, None, None))[2]
        described = ""
        if element:
            for ref in structure["elements"][element].get("descriptions", []):
                other = structure["elements"].get(ref, {})
                sheet = next(s for s, _, n in sheets if n == other.get("sheet"))
                values = {address(c["address"]): str(c.get("value") or "") for c in sheet["cells"]}
                described += "".join(norm(values.get(address(c["address"]), "")) for c in other.get("cells", []))
        for role, text in (("caption", t["title"]), ("note", t["note"])):
            if text:
                m.setdefault(f"{role}_linked", [0, 0])
                m[f"{role}_linked"][0] += int(norm(text) in described)
                m[f"{role}_linked"][1] += 1
    # -- figures ---------------------------------------------------------
    for figure in truth.get("figures", []):
        pictures = [a["picture"] for a in extraction.get("assets", []) if a.get("picture")]
        best = max(pictures, key=lambda p: len(p.get("shapes", [])), default=None)
        m["figure_found"] = [int(best is not None), 1]
        if best is not None:
            m["figure_kind"] = [int(best["kind"] == "diagram"), 1]
            m["figure_records"] = [int(best["basis"] == "records"), 1]
            m.update(graph_measures(figure, best, boxes=False))
            if not m["graph_exact"][0]:
                notes.append("figure graph differs")
    return m, notes, remarks


# ---------------------------------------------------------------------------
# Pictures
# ---------------------------------------------------------------------------


def iou(a, b):
    ax, ay, aw, ah = a
    bx, by, bw, bh = b
    w = min(ax + aw, bx + bw) - max(ax, bx)
    h = min(ay + ah, by + bh) - max(ay, by)
    if w <= 0 or h <= 0:
        return 0.0
    return w * h / (aw * ah + bw * bh - w * h)


def pair(truths, founds, score, least):
    """Each recorded item with the found item scoring highest with it."""
    scores = sorted(((score(t, f), ti, fi) for ti, t in enumerate(truths) for fi, f in enumerate(founds)), key=lambda s: -s[0])
    out, used = {}, set()
    for value, ti, fi in scores:
        if value >= least and ti not in out and fi not in used:
            out[ti] = fi
            used.add(fi)
    return out


def near(a, b, within=14):
    if not a or not b:
        return False
    return all(abs(int(a[i : i + 2], 16) - int(b[i : i + 2], 16)) <= within for i in (0, 2, 4))


def by_place(boxes, least, text_key="text"):
    if boxes:
        return (lambda t, f: iou(t["box"], f["box"])), least
    return (lambda t, f: sim(t.get(text_key, ""), f.get(text_key, ""))), 0.6


def graph_measures(truth, picture, boxes):
    m = {}
    shapes, wanted = picture.get("shapes", []), truth["shapes"]
    score, least = by_place(boxes, 0.5)
    pairs = pair(wanted, shapes, score, least)
    m["shape_r"] = [len(pairs), len(wanted)]
    m["shape_p"] = [len(pairs), len(shapes)]
    m["shape_geometry"] = [sum(wanted[t]["geometry"] == shapes[f]["geometry"] for t, f in pairs.items()), len(pairs)]
    for t, f in pairs.items():
        key = f"shape_geometry@{wanted[t]['geometry']}"
        m.setdefault(key, [0, 0])
        m[key][0] += int(wanted[t]["geometry"] == shapes[f]["geometry"])
        m[key][1] += 1
    m["shape_text"] = [sum(norm(wanted[t]["text"]) == norm(shapes[f].get("text", "")) for t, f in pairs.items()), len(pairs)]
    filled = [(t, f) for t, f in pairs.items() if wanted[t].get("fill")]
    m["shape_fill"] = [sum(near(wanted[t]["fill"], shapes[f].get("fill")) for t, f in filled), len(filled)]
    read_as = {wanted[t]["text"]: shapes[f]["id"] for t, f in pairs.items()}
    inside = [(t, f) for t, f in pairs.items() if wanted[t].get("inside")]
    m["shape_inside"] = [sum(shapes[f].get("inside") is not None and shapes[f].get("inside") == read_as.get(wanted[t]["inside"]) for t, f in inside), len(inside)]
    lines, want_lines = picture.get("connectors", []), truth["connectors"]

    def joins(want, line, strict):
        a, b = read_as.get(want["from"]), read_as.get(want["to"])
        if a is None or b is None:
            return False
        ends = (line.get("from"), line.get("to"))
        if not strict:
            return set(ends) == {a, b}
        if want["arrow"] == "to":
            return ends == (a, b) and line["arrow"] == "to"
        return set(ends) == {a, b} and line["arrow"] == want["arrow"]

    for name, strict in (("connector", True), ("connector_ends", False)):
        used, hit, labelled, label_ok = set(), 0, 0, 0
        for want in want_lines:
            at = next((i for i, line in enumerate(lines) if i not in used and joins(want, line, strict)), None)
            if at is not None:
                used.add(at)
                hit += 1
                if strict and want.get("text"):
                    labelled += 1
                    label_ok += int(norm(lines[at].get("text", "")) == norm(want["text"]))
        m[f"{name}_r"] = [hit, len(want_lines)]
        m[f"{name}_p"] = [hit, len(lines)]
        if strict:
            m["connector_text"] = [label_ok, labelled]
            strict_hit = hit
    whole = len(pairs) == len(wanted) == len(shapes) and m["shape_geometry"][0] == len(pairs) and strict_hit == len(want_lines) == len(lines)
    m["graph_exact"] = [int(whole), 1]
    m["graph_exact_text"] = [int(whole and m["shape_text"][0] == len(pairs) and m["connector_text"][0] == m["connector_text"][1]), 1]
    return m


def list_measures(name, wanted, found, boxes, least, checks):
    """Marks, controls or marked words found against those recorded:
    `checks` names what must agree and how."""
    m = {}
    score, least = by_place(boxes, least, "text" if name != "control" else "label")
    pairs = pair(wanted, found, score, least)
    m[f"{name}_r"] = [len(pairs), len(wanted)]
    m[f"{name}_p"] = [len(pairs), len(found)]
    for label, same in checks.items():
        applicable = [(t, f) for t, f in pairs.items() if same(wanted[t], found[f]) is not None]
        m[f"{name}_{label}"] = [sum(bool(same(wanted[t], found[f])) for t, f in applicable), len(applicable)]
    whole = len(pairs) == len(wanted) == len(found) and all(v[0] == v[1] for k, v in m.items() if not k.endswith(("_text", "_label")))
    m[f"{name}_exact"] = [int(whole), 1]
    return m


def text_same(key):
    def same(want, got):
        if key not in want:
            return None if key not in got else False
        return norm(want[key]) == norm(got.get(key, ""))

    return same


def chart_measures(truth, picture):
    m = {}
    chart = picture.get("chart")
    m["chart_found"] = [int(chart is not None), 1]
    m["chart_exact"] = [0, 1]
    if chart is None:
        return m
    kind = chart["type"] == truth["type"] and chart.get("horizontal") == truth.get("horizontal") and chart.get("stacked") == truth.get("stacked")
    m["chart_type"] = [int(kind), 1]
    cats, want_cats = chart["categories"], truth["categories"]
    m["chart_category_count"] = [int(len(cats) == len(want_cats)), 1]
    if len(cats) == len(want_cats):
        m["chart_category_text"] = [sum(norm(a) == norm(b) for a, b in zip(cats, want_cats)), len(cats)]
    series, want_series = chart["series"], truth["series"]
    m["chart_series_count"] = [int(len(series) == len(want_series)), 1]
    pairs = pair(want_series, series, lambda t, f: 1.0 if near(t["color"], f["color"], 24) and t["type"] == f["type"] else 0.0, 1.0)
    m["chart_series_r"] = [len(pairs), len(want_series)]
    low, high = truth["axis"]
    values = right = named = name_ok = 0
    for t, f in pairs.items():
        if "name" in want_series[t]:
            named += 1
            name_ok += int(norm(series[f].get("name", "")) == norm(want_series[t]["name"]))
        if len(series[f]["values"]) != len(want_series[t]["values"]):
            values += len(want_series[t]["values"])
            continue
        for got, want in zip(series[f]["values"], want_series[t]["values"]):
            values += 1
            right += int(got is not None and abs(got - want) <= 0.02 * (high - low))
    lost = sum(len(s["values"]) for i, s in enumerate(want_series) if i not in pairs)
    m["chart_values"] = [right, values + lost]
    m["chart_series_name"] = [name_ok, named]
    axis = chart["value_axis"]
    m["chart_axis"] = [int(abs(axis["min"] - low) < 1e-6 or axis["min"] > low) and int(axis["max"] <= high + 1e-6), 1]
    m["chart_exact"] = [int(kind and len(cats) == len(want_cats) and len(pairs) == len(want_series) == len(series) and right == values + lost), 1]
    return m


def inside(region, point, slack):
    """Whether a point of the picture lies in a block: within its box turned
    clockwise by its angle about the box's middle, `slack` pixels beyond."""
    x, y, w, h = region["box"]
    dx, dy = point[0] - (x + w / 2), point[1] - (y + h / 2)
    a = math.radians(region.get("angle", 0.0))
    level = (dx * math.cos(a) + dy * math.sin(a), -dx * math.sin(a) + dy * math.cos(a))
    return abs(level[0]) <= w / 2 + slack and abs(level[1]) <= h / 2 + slack


def region_measures(truth, layout):
    """How the blocks ARP parts a page into stand to those it was set in:
    each table found where it is drawn and at its slant, its cells within it,
    each run of text in one block, runs apart kept apart, and the blocks read
    in the order they are set."""
    m, notes = {}, []
    found = [r for r in layout.get("regions", []) if r["kind"] != "figure"]
    texts = truth["texts"]
    middle = lambda i: (texts[i]["box"][0] + texts[i]["box"][2] / 2, texts[i]["box"][1] + texts[i]["box"][3] / 2)
    slack = 4

    def owner(i, kind=None):
        return next((n for n, r in enumerate(found) if (kind is None or r["kind"] == kind) and inside(r, middle(i), slack)), None)

    tables = [r for r in truth["regions"] if r["kind"] == "table"]
    found_tables = [r for r in found if r["kind"] == "table"]
    pairs = pair(tables, found_tables, lambda t, f: iou(t["box"], f["box"]), 0.5)
    m["region_table_r"] = [len(pairs), len(tables)]
    m["region_table_p"] = [len(pairs), len(found_tables)]
    m["region_angle"] = [sum(abs(tables[t]["angle"] - found_tables[f].get("angle", 0.0)) <= 0.5 for t, f in pairs.items()), len(tables)]
    cells = [i for t in tables for i in t["texts"]]
    m["region_cells"] = [sum(owner(i, "table") is not None for i in cells), len(cells)]
    runs = [r for r in truth["regions"] if r["kind"] == "text" and not r.get("heading")]
    owners = [[owner(i, "text") for i in r["texts"]] for r in runs]
    m["region_text_whole"] = [sum(len(set(o)) == 1 and o[0] is not None for o in owners), len(runs)]
    apart = [(a, b) for a in range(len(runs)) for b in range(a + 1, len(runs))]
    m["region_text_apart"] = [sum(not (set(owners[a]) & set(owners[b])) - {None} for a, b in apart), len(apart)]
    order = [owner(r["texts"][0]) if r["texts"] else None for r in truth["regions"]]
    m["region_order"] = [int(None not in order and order == sorted(order)), 1]
    whole = all(m[k][0] == m[k][1] for k in ("region_table_r", "region_table_p", "region_angle", "region_cells", "region_text_whole", "region_text_apart", "region_order"))
    m["regions_exact"] = [int(whole), 1]
    if not whole:
        notes.append("blocks differ: " + ", ".join(k[len("region_"):] for k in ("region_table_r", "region_table_p", "region_angle", "region_cells", "region_text_whole", "region_text_apart", "region_order") if m[k][0] != m[k][1]))
    return m, notes


def evaluate_picture(truth, extraction):
    m, notes = {}, []
    asset = (extraction.get("assets") or [None])[0]
    m["asset"] = [int(asset is not None), 1]
    if asset is None:
        return m, ["no asset"]
    picture = asset.get("picture") or {}
    ocr = asset.get("ocr") or {}
    kind = picture.get("kind", "none")
    m["kind"] = [int(kind in truth["kind"]), 1]
    if kind not in truth["kind"]:
        notes.append(f"kind {kind}, not {'/'.join(truth['kind'])}")
    boxes = truth.get("boxes", True) and picture.get("size") == truth["size"]
    # -- the words --------------------------------------------------------
    read = norm(ocr.get("text", ""))
    wanted = [norm(t["text"]) for t in truth["texts"]]
    if wanted:
        m["ocr_strings"] = [sum(w in read for w in wanted), len(wanted)]
        m["ocr_chars_r"] = [round(sum(partial(w, read) * len(w) for w in wanted), 2), sum(len(w) for w in wanted)]
        both = sum((Counter("".join(wanted)) & Counter(read)).values())
        m["ocr_chars_p"] = [both, len(read)]
    else:
        m["ocr_empty"] = [int(not read), 1]
    # -- what it shows ----------------------------------------------------
    category = truth["category"]
    if category in ("table", "page"):
        layout = ocr.get("layout") or {"cells": [], "merges": [], "tables": []}
        founds, _, _ = read_tables(layout, "text")
        pairs, spare = match_tables(truth["tables"], founds, True)
        m["table_r"] = [len(pairs), 1]
        m["table_p"] = [len(pairs), len(pairs) + spare]
        if pairs:
            measures = table_measures(truth["tables"][0], pairs[0], True)
            m.update(measures)
            if truth["tables"][0]["header_rows"] and pairs[0].get("header_rows") is not None:
                m["ocr_header_rows"] = [int(pairs[0]["header_rows"] == truth["tables"][0]["header_rows"]), 1]
            if not measures["structure"][0]:
                t, f = truth["tables"][0], pairs[0]
                notes.append(f"table {len(t['grid'])}x{len(t['grid'][0])} read as {len(f['grid'])}x{len(f['grid'][0])}")
        else:
            notes.append("table not found")
    if "regions" in truth and boxes:
        measures, more = region_measures(truth, ocr.get("layout") or {})
        m.update(measures)
        notes += more
    if category == "diagram":
        m.update(graph_measures(truth, picture, boxes))
        if not m["graph_exact"][0]:
            notes.append(f"graph: shapes {m['shape_r']} of {len(picture.get('shapes', []))} found, connectors {m['connector_r']} of {len(picture.get('connectors', []))} found")
    else:
        m["spurious_shapes"] = [len(picture.get("shapes", [])), 1]
    if category == "chart":
        m.update(chart_measures(truth["chart"], picture))
        if not m["chart_exact"][0]:
            notes.append("chart differs" if picture.get("chart") else "chart not read")
    else:
        m["spurious_chart"] = [int("chart" in picture), 1]
    mark_checks = {"kind": lambda t, f: t["kind"] == f["kind"], "checked": lambda t, f: t["checked"] == f["checked"], "text": text_same("text")}
    if "marks" in truth:
        m.update(list_measures("mark", truth["marks"], picture.get("marks", []), boxes, 0.3, mark_checks))
    else:
        m["spurious_marks"] = [len(picture.get("marks", [])), 1]
    if "controls" in truth:
        checks = {"kind": lambda t, f: t["kind"] == f["kind"], "label": text_same("label"), "text": text_same("text")}
        m.update(list_measures("control", truth["controls"], picture.get("controls", []), boxes, 0.5, checks))
    else:
        m["spurious_controls"] = [len(picture.get("controls", [])), 1]
    if "emphasis" in truth:
        def style(t, f):
            for key in ("strike", "underline"):
                if t.get(key):
                    return bool(f.get(key))
            for key in ("color", "highlight"):
                if key in t:
                    return near(t[key], f.get(key), 40)
            return False

        m.update(list_measures("emphasis", truth["emphasis"], picture.get("emphasis", []), boxes, 0.3, {"style": style, "text": text_same("text")}))
        for item in truth["emphasis"]:
            key = next(k for k in ("color", "highlight", "strike", "underline") if k in item)
            got = [f for f in picture.get("emphasis", []) if (iou(item["box"], f["box"]) >= 0.3 if boxes else sim(item["text"], f["text"]) >= 0.6)]
            m.setdefault(f"emphasis_r@{key}", [0, 0])
            m[f"emphasis_r@{key}"][0] += int(any(style(item, f) for f in got))
            m[f"emphasis_r@{key}"][1] += 1
    else:
        m["spurious_emphasis"] = [len(picture.get("emphasis", [])), 1]
    for name in ("mark_exact", "control_exact", "emphasis_exact"):
        if name in m and not m[name][0]:
            notes.append(f"{name.split('_')[0]}s differ")
    return m, notes


# ---------------------------------------------------------------------------
# Reports
# ---------------------------------------------------------------------------

PROSE_COLUMNS = ["para_one_cell", "list_one_cell", "texts_apart", "para_unbroken", "para_spaces", "cell_unbroken", "text_found", "text_order_all"]
PDF_COLUMNS = ["text_found", "same_codes", "text_order_all", "para_one_cell", "texts_apart", "table_r", "table_p", "size", "structure", "exact", "cells", "merge_r", "merge_p", "column_headers", "row_headers", "header_links", "caption_linked", "note_linked"]
SCAN_COLUMNS = ["text_found", "text_chars", "table_r", "table_p", "size", "structure", "cells", "cell_chars", "merge_r", "merge_p"]
PICTURE_COLUMNS = ["kind", "ocr_strings", "ocr_chars_r", "ocr_chars_p"]
SECTIONS = {
    "table": ["kind", "table_r", "table_p", "size", "structure", "cells", "cell_chars", "merge_r", "merge_p", "exact"],
    "diagram": ["kind", "shape_r", "shape_p", "shape_geometry", "shape_text", "shape_fill", "shape_inside", "connector_r", "connector_p", "connector_ends_r", "connector_text", "graph_exact", "graph_exact_text"],
    "chart": ["kind", "chart_found", "chart_type", "chart_category_count", "chart_category_text", "chart_series_count", "chart_series_name", "chart_values", "chart_exact"],
    "screen": ["kind", "control_r", "control_p", "control_kind", "control_label", "control_text", "control_exact", "mark_r", "mark_p", "mark_checked"],
    "marks": ["kind", "mark_r", "mark_p", "mark_kind", "mark_checked", "mark_text", "mark_exact"],
    "emphasis": ["kind", "emphasis_r", "emphasis_p", "emphasis_style", "emphasis_text", "emphasis_exact"],
    "page": ["kind", "table_r", "structure", "cells", "region_table_r", "region_table_p", "region_angle", "region_cells", "region_text_whole", "region_text_apart", "region_order", "regions_exact"],
}


def percent(value):
    if not value or not value[1]:
        return "–"
    return f"{100 * value[0] / value[1]:.1f}% ({value[0]:g}/{value[1]:g})"


def table_md(groups, names, columns, label):
    lines = [f"| {label} | 件数 | " + " | ".join(columns) + " |", "|---|---:|" + "---:|" * len(columns)]
    for name in names:
        if name in groups:
            lines.append(f"| {name.split('=', 1)[-1]} | {groups[name]['cases']} | " + " | ".join(percent(groups[name]["measures"].get(c)) for c in columns) + " |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("corpus", type=Path)
    parser.add_argument("run", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    out = args.out or args.run / "report"
    out.mkdir(parents=True, exist_ok=True)
    groups = defaultdict(lambda: {"cases": 0, "measures": defaultdict(lambda: [0, 0])})
    cases, kinds = [], Counter()
    for source in ("pdf", "pictures"):
        for path in sorted((args.corpus / source / "truth").glob("*.json")):
            truth = json.loads(path.read_text(encoding="utf-8"))
            name = truth["id"]
            suffix = "pdf" if source == "pdf" else "xlsx"
            extraction_path = args.run / ".arp/changes" / source / f"{name}.{suffix}" / "extraction.json"
            if not (args.run / "docs" / source / f"{name}.{suffix}").exists():
                continue
            features = truth.get("features", {})
            if source == "pdf":
                way = "scan" if truth["producer"] == "scan" else "digital"
                keys = [f"pdf/{way}", f"pdf/{way}/producer={truth['producer']}", f"pdf/{way}/category={truth['category']}", f"pdf/{way}/rules={features.get('rules')}"]
                if way == "scan":
                    keys += [f"pdf/scan/degrade={features.get('degrade')}", f"pdf/scan/dpi={features.get('dpi')}"]
                if "tagged" in features:
                    keys.append(f"pdf/digital/tagged={truth['producer']}-{features['tagged']}")
                keys += [f"pdf/digital/{feature}={features[feature]}" for feature in ("paragraphs", "align") if feature in features and way == "digital"]
                keys += [f"pdf/{way}/{feature}={features[feature]}" for feature in ("page", "draw", "order", "watermark", "furniture") if feature in features]
            else:
                category = truth["category"]
                keys = ["pictures", f"pictures/category={category}", f"pictures/degrade={truth['degrade']}", f"pictures/{category}", f"pictures/{category}/degrade={truth['degrade']}"]
                for feature in ("rules", "table_kind", "template", "form", "labels", "maker", "layout", "tilt"):
                    if feature in features:
                        keys.append(f"pictures/{category}/{feature}={features[feature]}")
            if not extraction_path.exists():
                measures, notes, remarks = {"imported": [0, 1]}, ["not imported"], []
            else:
                extraction = json.loads(extraction_path.read_text(encoding="utf-8"))
                remarks = []
                try:
                    if source == "pdf":
                        # The structure view is compared for documents with text of their own only.
                        view = None if truth["producer"] == "scan" else structure_of(args.run / "structure" / f"{name}.yml")
                        measures, notes, remarks = evaluate_pdf(truth, extraction, view)
                    else:
                        measures, notes = evaluate_picture(truth, extraction)
                        kinds[truth["category"], (extraction.get("assets") or [{}])[0].get("picture", {}).get("kind", "none")] += 1
                except Exception as error:  # a case the comparison cannot read is reported, not dropped
                    measures, notes = {}, [f"evaluation error: {type(error).__name__}: {error}"]
                measures["imported"] = [1, 1]
            for key in keys:
                groups[key]["cases"] += 1
                for measure, (right, total) in measures.items():
                    groups[key]["measures"][measure][0] += right
                    groups[key]["measures"][measure][1] += total
            cases.append({"id": name, "source": source, "groups": keys[1:], "measures": measures, "notes": notes, "remarks": remarks})
    for group in groups.values():
        group["measures"] = {k: [round(v[0], 2), v[1]] for k, v in sorted(group["measures"].items())}
    run = json.loads((args.run / "run.json").read_text(encoding="utf-8")) if (args.run / "run.json").exists() else {}
    report = {"run": run, "groups": dict(sorted(groups.items())), "picture_kinds": [[a, b, n] for (a, b), n in sorted(kinds.items())]}
    (out / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    with (out / "cases.jsonl").open("w", encoding="utf-8") as lines:
        for case in cases:
            lines.write(json.dumps(case, ensure_ascii=False) + "\n")

    names = sorted(groups)
    md = [f"# PDF・画像の構造推定の評価結果（ocr_engine: {run.get('engine', '?')}）", ""]
    for name, record in run.get("sets", {}).items():
        md.append(f"- {name}: {record['documents']} 件を {record['seconds']} 秒で取り込み（1件あたり {record['seconds_per_document']} 秒）、失敗 {record['summary']['failed'] if record.get('summary') else '?'} 件")
    md += ["", "値は「正しかった数 / 対象の数」の割合です。各指標の定義は build/structure_evaluation/README.md を参照してください。", ""]
    if "pdf/digital" in groups:
        md += ["## PDF（文字を持つPDF）", "", table_md(groups, ["pdf/digital"] + [n for n in names if n.startswith("pdf/digital/producer=")], PDF_COLUMNS, "作成元"), ""]
        md += [table_md(groups, [n for n in names if n.startswith("pdf/digital/category=")], PDF_COLUMNS, "文書の種類"), ""]
        md += [table_md(groups, [n for n in names if n.startswith("pdf/digital/rules=")], PDF_COLUMNS, "罫線"), ""]
        md += [table_md(groups, [n for n in names if n.startswith("pdf/digital/tagged=")], PDF_COLUMNS, "タグ"), ""]
        prose = [n for n in names if n.startswith(("pdf/digital/paragraphs=", "pdf/digital/align="))]
        md += ["### 段落の連結", "", "タグのないPDFは行の並びから段落を推定する。texts_apart は別々の文章が連結されなかった割合。", ""]
        md += [table_md(groups, ["pdf/digital"] + [n for n in names if n.startswith(("pdf/digital/producer=", "pdf/digital/tagged="))], PROSE_COLUMNS, "作成元・タグ"), ""]
        md += [table_md(groups, ["pdf/digital/category=prose", "pdf/digital/category=text", "pdf/digital/category=twocol"] + prose, PROSE_COLUMNS, "文章の組み方"), ""]
        by_kind = groups["pdf/digital"]["measures"]
        kinds_ = sorted({k.split("@")[1] for k in by_kind if "@" in k and not k.startswith("shape")})
        columns = ["size", "structure", "exact", "cells", "column_headers", "row_headers", "header_links"]
        md += ["### 表の種類別（対応付いた表）", "", "| 表の種類 | " + " | ".join(columns) + " |", "|---|" + "---:|" * len(columns)]
        md += [f"| {kind} | " + " | ".join(percent(by_kind.get(f"{c}@{kind}")) for c in columns) + " |" for kind in kinds_]
        figure = ["figure_found", "figure_kind", "figure_records", "shape_r", "shape_p", "shape_geometry", "shape_text", "connector_r", "connector_p", "connector_text", "graph_exact", "graph_exact_text"]
        md += ["", "### ページに描かれた図（rl-figure）", "", table_md(groups, ["pdf/digital/category=figure"], figure, "文書の種類"), ""]
    if "pdf/scan" in groups:
        md += ["## PDF（ページ全体が画像のPDF）", "", table_md(groups, ["pdf/scan"] + [n for n in names if n.startswith("pdf/scan/")], SCAN_COLUMNS, "条件"), ""]
    if "pictures" in groups:
        md += ["## 画像", "", table_md(groups, ["pictures"] + [n for n in names if n.startswith("pictures/category=")], PICTURE_COLUMNS, "画像の種類"), ""]
        md += [table_md(groups, [n for n in names if n.startswith("pictures/degrade=")], PICTURE_COLUMNS, "劣化"), ""]
        found = sorted({b for _, b in kinds})
        md += ["### 種類の判定（行: 描いた種類、列: 判定された kind）", "", "| 描いた種類 | " + " | ".join(found) + " |", "|---|" + "---:|" * len(found)]
        md += [f"| {a} | " + " | ".join(str(kinds.get((a, b), 0) or "") for b in found) + " |" for a in sorted({a for a, _ in kinds})]
        md.append("")
        for category, columns in SECTIONS.items():
            if f"pictures/{category}" in groups:
                md += [f"### {category}", "", table_md(groups, [f"pictures/{category}"] + [n for n in names if n.startswith(f"pictures/{category}/")], columns, "条件"), ""]
        spurious = ["spurious_shapes", "spurious_chart", "spurious_marks", "spurious_controls", "spurious_emphasis"]
        md += ["### 描いていないものの検出（1枚あたりの個数×100）", "", table_md(groups, [n for n in names if n.startswith("pictures/category=")], spurious, "画像の種類"), ""]
        geometry = groups.get("pictures/diagram", {}).get("measures", {})
        shapes = sorted(k.split("@")[1] for k in geometry if k.startswith("shape_geometry@"))
        if shapes:
            md += ["### 図形の種類別の判定", "", "| 図形 | 正しく判定 |", "|---|---:|"] + [f"| {s} | {percent(geometry[f'shape_geometry@{s}'])} |" for s in shapes] + [""]
        marked = groups.get("pictures/emphasis", {}).get("measures", {})
        styles = sorted(k.split("@")[1] for k in marked if k.startswith("emphasis_r@"))
        if styles:
            md += ["### 強調の種類別の検出", "", "| 強調 | 検出 |", "|---|---:|"] + [f"| {s} | {percent(marked[f'emphasis_r@{s}'])} |" for s in styles] + [""]
    (out / "report.md").write_text("\n".join(md) + "\n", encoding="utf-8")
    print(f"{len(cases)} cases; report in {out}")


if __name__ == "__main__":
    main()
