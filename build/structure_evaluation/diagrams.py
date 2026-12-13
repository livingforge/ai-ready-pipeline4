"""Diagrams as specifications: shapes, the lines joining them and the words
beside the lines, in the units of a canvas `size`. The picture corpus
draws them as pixels and the PDF corpus as page drawings, so both are read
against the same record.

    shapes      {geometry, box [x0, y0, x1, y1], text, fill?, outline?, inside?}
    connectors  {points, arrow (to, both, none), dash?, colour?, text?, text_at?, from, to}
"""

PROCESS = ["受注登録", "在庫引当", "出荷指示", "請求処理", "入金確認", "承認依頼", "データ取込", "帳票出力", "見積作成", "発注処理", "検収処理", "マスタ更新", "通知送信", "計画立案", "実績集計", "品質検査"]
DECIDE = ["入力確認", "在庫確認", "与信確認", "承認判定", "重複確認", "期限確認"]
SIDE = ["エラー表示", "再入力", "差戻し", "担当者連絡", "保留登録", "手動対応"]
SYSTEMS = ["業務端末", "管理端末", "認証サーバ", "APIサーバ", "Webサーバ", "基幹システム", "会計システム", "倉庫システム", "帳票サーバ", "監視サーバ", "バッチサーバ", "顧客DB", "受注DB", "在庫DB", "ログ保管"]
FRAMES = ["社内ネットワーク", "クラウド", "本社", "データセンター", "工場", "外部サービス"]
LINKS = ["HTTPS", "SQL", "REST", "CSV", "FTP", "API", "通知", "同期"]
ORG = ["社長", "営業本部", "開発本部", "管理本部", "第一営業部", "第二営業部", "設計課", "品質課", "総務課", "経理課", "購買課", "製造課"]
FILLS = ["DDEBF7", "E2EFDA", "F8CBAD", "FFF2CC", "D9D9D9", "EAD1DC", "CFE2F3"]
LINES = ["000000", "1F4E79", "595959", "C00000"]


def _shape(geometry, cx, cy, w, h, text, **more):
    return {"geometry": geometry, "box": [cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2], "text": text, **more}


def _style(rng, filled):
    """The fill and outline of the shapes of one diagram."""
    if filled == "fill":
        return lambda: {"fill": rng.choice(FILLS), "outline": False}
    if filled == "both":
        return lambda: {"fill": rng.choice(FILLS)}
    return lambda: {}


def flow(rng):
    """A flowchart down the page: decisions branch to the right, and one
    branch may return to an earlier step."""
    w, h, gap = rng.choice([140, 160]), rng.choice([50, 58]), rng.choice([44, 56])
    side_gap = 90
    style = _style(rng, rng.choice(["none", "none", "both"]))
    count = rng.randrange(3, 7)
    names = rng.sample(PROCESS, count)
    decisions = rng.sample(DECIDE, 3)
    sides = rng.sample(SIDE, 3)
    cx, y = 40 + w / 2, 30
    shapes, connectors, kinds = [], [], []
    for n in range(count):
        if n == 0:
            kind, text = "roundRect", "開始"
        elif n == count - 1:
            kind, text = "roundRect", "終了"
        elif rng.random() < 0.35 and decisions and kinds[-1] != "diamond":
            kind, text = "diamond", decisions.pop()
        else:
            kind, text = rng.choice(["rect", "rect", "rect", "parallelogram"]), names[n]
        height = h + 34 if kind == "diamond" else h
        width = w + 40 if kind == "diamond" else w
        shapes.append(_shape(kind, cx, y + height / 2, width, height, text, **(style() if kind != "diamond" else {})))
        kinds.append(kind)
        y += height + gap
    main = list(shapes)
    yes, no = rng.choice([("はい", "いいえ"), ("OK", "NG"), ("Yes", "No")])
    side_x = cx + (w + 40) / 2 + side_gap + w / 2
    for n in range(count - 1):
        a, b = main[n], main[n + 1]
        line = {"points": [(cx, a["box"][3]), (cx, b["box"][1])], "arrow": "to", "from": a["text"], "to": b["text"]}
        if kinds[n] == "diamond":
            line.update(text=yes, text_at=(cx + 10, (a["box"][3] + b["box"][1]) / 2 - 9, "l"))
            cy = (a["box"][1] + a["box"][3]) / 2
            side = _shape("rect", side_x, cy, w, h, sides.pop(), **style())
            shapes.append(side)
            connectors.append({"points": [(a["box"][2], cy), (side["box"][0], cy)], "arrow": "to", "from": a["text"], "to": side["text"], "text": no, "text_at": ((a["box"][2] + side["box"][0]) / 2, cy - 22, "m")})
            if len(shapes) == count + 1 and rng.random() < 0.6:
                target = main[rng.randrange(0, n)]
                ty = (target["box"][1] + target["box"][3]) / 2
                connectors.append({"points": [(side_x, side["box"][1]), (side_x, ty), (target["box"][2], ty)], "arrow": "to", "from": side["text"], "to": target["text"]})
        connectors.append(line)
    width = side_x + w / 2 + 40 if len(shapes) > count else cx + w / 2 + 60
    return {"template": "flow", "size": (width, y - gap + 30), "shapes": shapes, "connectors": connectors}


def pipeline(rng):
    """Steps left to right, with stores or helpers under some of them."""
    w, h, gap = rng.choice([120, 140]), rng.choice([50, 60]), rng.choice([70, 90])
    style = _style(rng, rng.choice(["none", "fill", "both"]))
    count = rng.randrange(3, 6)
    names = rng.sample(PROCESS, count)
    below = rng.sample(SYSTEMS, count)
    labelled = rng.random() < 0.5
    dash = (8, 5) if rng.random() < 0.2 else None
    colour = rng.choice(LINES)
    shapes, connectors = [], []
    y = 40 + h / 2
    top = []
    for n in range(count):
        cx = 30 + w / 2 + n * (w + gap)
        kind = rng.choice(["rect", "rect", "roundRect", "hexagon", "ellipse"])
        top.append(_shape(kind, cx, y, w, h, names[n], **style()))
    shapes += top
    for a, b in zip(top, top[1:]):
        line = {"points": [(a["box"][2], y), (b["box"][0], y)], "arrow": "to", "colour": colour, "from": a["text"], "to": b["text"]}
        if labelled and rng.random() < 0.7:
            line.update(text=rng.choice(LINKS), text_at=((a["box"][2] + b["box"][0]) / 2, y - 22, "m"))
        connectors.append(line)
    height = y + h / 2 + 30
    if rng.random() < 0.6:
        y2 = y + h / 2 + 70 + h / 2 + 10
        for n in rng.sample(range(count), rng.randrange(1, min(3, count) + 1)):
            a = top[n]
            cx = (a["box"][0] + a["box"][2]) / 2
            kind = rng.choice(["can", "rect", "can"])
            tall = h + 30 if kind == "can" else h
            b = _shape(kind, cx, y2, w - 10, tall, below[n], **(style() if kind != "can" else {}))
            shapes.append(b)
            connectors.append({"points": [(cx, a["box"][3]), (cx, b["box"][1])], "arrow": rng.choice(["to", "to", "both"]), "dash": dash, "colour": colour, "from": a["text"], "to": b["text"]})
        height = y2 + (h + 30) / 2 + 30
    return {"template": "pipeline", "size": (30 + count * (w + gap) - gap + 30, height), "shapes": shapes, "connectors": connectors}


def tree(rng):
    """An organisation chart: a root over its children, one of which may
    have children of its own, joined by lines that turn."""
    w, h, gap_x, gap_y = rng.choice([120, 130]), 46, 30, rng.choice([60, 70])
    style = _style(rng, rng.choice(["none", "both"]))
    arrow = rng.choice(["to", "to", "none"])
    names = rng.sample(ORG[1:], 7)
    children = rng.randrange(2, 5)
    total = children * w + (children - 1) * gap_x
    left = 30
    root = _shape("rect", left + total / 2, 30 + h / 2, w, h, ORG[0], **style())
    shapes, connectors = [root], []
    row = []
    y = 30 + h + gap_y + h / 2
    for n in range(children):
        child = _shape("rect", left + w / 2 + n * (w + gap_x), y, w, h, names.pop(), **style())
        row.append(child)
        shapes.append(child)
        cx = (child["box"][0] + child["box"][2]) / 2
        mid = root["box"][3] + gap_y / 2
        rx = (root["box"][0] + root["box"][2]) / 2
        points = [(rx, root["box"][3]), (rx, mid), (cx, mid), (cx, child["box"][1])] if abs(cx - rx) > 1 else [(rx, root["box"][3]), (cx, child["box"][1])]
        connectors.append({"points": points, "arrow": arrow, "from": root["text"], "to": child["text"]})
    height = y + h / 2 + 30
    if rng.random() < 0.5:
        parent = rng.choice(row)
        px = (parent["box"][0] + parent["box"][2]) / 2
        y2 = y + h + gap_y - 10
        for n in range(rng.randrange(1, 3)):
            leaf = _shape("roundRect", px, y2 + n * (h + 34), w, h, names.pop(), **style())
            above = parent if n == 0 else shapes[-1]
            shapes.append(leaf)
            connectors.append({"points": [(px, above["box"][3]), (px, leaf["box"][1])], "arrow": arrow, "from": above["text"], "to": leaf["text"]})
            height = leaf["box"][3] + 30
    return {"template": "tree", "size": (left + total + 30, height), "shapes": shapes, "connectors": connectors}


def system(rng):
    """Two frames with systems in each, joined inside a frame and across."""
    w, h, gap_y = rng.choice([140, 160]), rng.choice([56, 64]), 56
    style = _style(rng, rng.choice(["fill", "fill", "none", "both"]))
    colour = rng.choice(LINES)
    rows = rng.randrange(2, 4)
    names = rng.sample(SYSTEMS, 2 * rows)
    titles = rng.sample(FRAMES, 2)
    frame_w, cross = w + 80, rng.choice([110, 130])
    top = 20
    frame_h = 46 + rows * h + (rows - 1) * gap_y + 30
    shapes, connectors, grid = [], [], {}
    for f in range(2):
        x0 = 20 + f * (frame_w + cross)
        shapes.append({"geometry": "rect", "box": [x0, top, x0 + frame_w, top + frame_h], "text": titles[f], "frame": True, "line": "808080"})
        keep = sorted(rng.sample(range(rows), rng.randrange(max(1, rows - 1), rows + 1)))
        for r in keep:
            name = names.pop()
            kind = "can" if name.endswith("DB") or name == "ログ保管" else rng.choice(["rect", "rect", "roundRect", "ellipse"])
            more = style() if kind not in ("can", "ellipse") else {}
            node = _shape(kind, x0 + frame_w / 2, top + 46 + h / 2 + r * (h + gap_y), w, h + (10 if kind == "can" else 0), name, inside=titles[f], **more)
            grid[f, r] = node
            shapes.append(node)
        for a, b in zip(keep, keep[1:]):
            if b == a + 1 and rng.random() < 0.6:
                na, nb = grid[f, a], grid[f, b]
                cx = (na["box"][0] + na["box"][2]) / 2
                connectors.append({"points": [(cx, na["box"][3]), (cx, nb["box"][1])], "arrow": "to", "colour": colour, "from": na["text"], "to": nb["text"]})
    links = rng.sample(LINKS, rows)
    for r in range(rows):
        if (0, r) in grid and (1, r) in grid:
            a, b = grid[0, r], grid[1, r]
            y = (a["box"][1] + a["box"][3]) / 2
            line = {"points": [(a["box"][2], y), (b["box"][0], y)], "arrow": rng.choice(["to", "to", "both"]), "colour": colour, "from": a["text"], "to": b["text"]}
            if rng.random() < 0.3:
                line["dash"] = (8, 5)
            if rng.random() < 0.6:
                line.update(text=links[r], text_at=((a["box"][2] + b["box"][0]) / 2, y - 22, "m"))
            connectors.append(line)
    return {"template": "system", "size": (20 + 2 * frame_w + cross + 20, top + frame_h + 20), "shapes": shapes, "connectors": connectors}


def hub(rng):
    """One system in the middle with others around it."""
    w, h = rng.choice([130, 150]), rng.choice([54, 62])
    style = _style(rng, rng.choice(["none", "fill", "both"]))
    gap_x, gap_y = 90, 60
    names = rng.sample(SYSTEMS, 5)
    cx, cy = 30 + w + gap_x + w / 2, 30 + h + gap_y + h / 2
    centre = _shape(rng.choice(["rect", "ellipse", "roundRect"]), cx, cy, w, h, names[0], **style())
    shapes, connectors = [centre], []
    places = {"left": (cx - w - gap_x, cy), "right": (cx + w + gap_x, cy), "top": (cx, cy - h - gap_y), "bottom": (cx, cy + h + gap_y)}
    for n, side in enumerate(rng.sample(list(places), rng.randrange(3, 5))):
        x, y = places[side]
        node = _shape("rect", x, y, w, h, names[n + 1], **style())
        shapes.append(node)
        points = {
            "left": [(node["box"][2], y), (centre["box"][0], y)], "right": [(node["box"][0], y), (centre["box"][2], y)],
            "top": [(x, node["box"][3]), (x, centre["box"][1])], "bottom": [(x, node["box"][1]), (x, centre["box"][3])],
        }[side]
        arrow = rng.choice(["to", "both", "to"])
        if rng.random() < 0.5:
            connectors.append({"points": points, "arrow": arrow, "from": node["text"], "to": centre["text"]})
        else:
            connectors.append({"points": points[::-1], "arrow": arrow, "from": centre["text"], "to": node["text"]})
    return {"template": "hub", "size": (cx + w / 2 + gap_x + w + 30, cy + h / 2 + gap_y + h + 30), "shapes": shapes, "connectors": connectors}


TEMPLATES = {"flow": flow, "pipeline": pipeline, "tree": tree, "system": system, "hub": hub}


def expected(spec, scale=1.0, offset=(0, 0)):
    """What a reader should find of the diagram `spec`, its boxes as
    [x, y, width, height] in the units the picture was saved in."""
    shapes = []
    for s in spec["shapes"]:
        x0, y0, x1, y1 = s["box"]
        item = {"geometry": s["geometry"], "text": s["text"], "box": [round((x0 + offset[0]) * scale), round((y0 + offset[1]) * scale), round((x1 - x0) * scale), round((y1 - y0) * scale)]}
        if s.get("fill"):
            item["fill"] = s["fill"]
        if s.get("inside"):
            item["inside"] = s["inside"]
        shapes.append(item)
    connectors = []
    for c in spec["connectors"]:
        item = {"from": c["from"], "to": c["to"], "arrow": c["arrow"]}
        if c.get("text"):
            item["text"] = c["text"]
        connectors.append(item)
    return {"kind": "diagram", "shapes": shapes, "connectors": connectors}
