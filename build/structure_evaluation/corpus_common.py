"""What the PDF and picture corpora share: the words they are written with,
the tables they show and how a text is compared.

A table is a dict:

    grid         rows of cell texts; a cell covered by a merge is ""
    merges       [row, column, rows, columns] of each merged cell
    header_rows  the rows at the top that head the columns
    key_cols     the columns at the left that name each record (None where
                 the table has no records to name)
    kind         how it was made (simple, grouped, rowgroup, totals, form,
                 sparse, matrix, longtext)
    title, note  the text set directly above and under it (or None)
"""

import random
import unicodedata

FONT_DIR = "C:/Windows/Fonts/"
# name -> (regular file, bold file, subfont index, CSS family)
FONTS = {
    "gothic": ("msgothic.ttc", "msgothic.ttc", 0, "MS Gothic"),
    "mincho": ("msmincho.ttc", "msmincho.ttc", 0, "MS Mincho"),
    "meiryo": ("meiryo.ttc", "meiryob.ttc", 0, "Meiryo"),
    "yugothic": ("YuGothR.ttc", "YuGothB.ttc", 0, "Yu Gothic"),
    "biz": ("BIZ-UDGothicR.ttc", "BIZ-UDGothicB.ttc", 0, "BIZ UDGothic"),
}

COMPANIES = ["青葉商事", "北斗電機", "三和工業", "東洋物産", "みなと運輸", "桜井製作所", "大和システム", "富士見食品", "日の出建設", "港南化学", "山手精密", "ひかり通信"]
PEOPLE = ["佐藤 健", "鈴木 美咲", "高橋 誠", "田中 由美", "伊藤 大輔", "渡辺 恵", "山本 翔", "中村 彩", "小林 直樹", "加藤 真理", "吉田 浩", "山田 花子"]
ITEMS = ["六角ボルト", "平ワッシャー", "循環ポンプ", "止水弁", "制御基板", "電源ユニット", "貯水タンク", "圧力センサー", "配線ケーブル", "冷却ファン", "操作パネル", "フィルター"]
DEPTS = ["営業部", "総務部", "開発部", "製造部", "品質管理部", "経理部", "購買部", "情報システム部"]
STATUSES = ["完了", "進行中", "未着手", "保留", "確認中"]
SCREENS = ["ログイン画面", "受注入力", "在庫照会", "出荷指示", "請求一覧", "顧客検索", "マスタ保守", "帳票出力"]
FIELDS = ["顧客コード", "受注日", "納品先", "担当者", "数量", "単価", "備考", "更新日時", "ステータス", "商品コード"]
TYPES = ["VARCHAR(20)", "INTEGER", "DATE", "DECIMAL(10,2)", "CHAR(8)", "TIMESTAMP", "BOOLEAN"]
REMARKS = ["要確認", "次回対応", "仕様変更あり", "顧客承認済み", "再見積が必要", "在庫僅少", "納期厳守", "代替品を検討"]
LONG = [
    "入力値が範囲外の場合はエラーメッセージを表示して処理を中断する",
    "締め処理の完了後は当月分の伝票を修正できないものとする",
    "一覧は更新日時の降順に並べ、先頭の二十件を表示する",
    "承認者が不在のときは代理承認者へ通知を送信する",
    "検索条件を指定しない場合は当日分のデータを対象とする",
    "取込みに失敗した行は理由を付けて別ファイルへ出力する",
]
MONTHS = ["4月", "5月", "6月", "7月", "8月", "9月", "10月", "11月", "12月", "1月", "2月", "3月"]
REGIONS = ["北海道", "東北", "関東", "中部", "近畿", "中国", "四国", "九州"]

SENTENCES = [
    "本書は受発注システムの基本設計を示す。",
    "対象範囲は受注、出荷、請求の三業務とする。",
    "利用者は社内ネットワークから本システムへ接続する。",
    "夜間バッチは毎日午前二時に起動し、前日分の実績を集計する。",
    "障害が発生した場合は運用担当者へ直ちに通知する。",
    "マスタの変更は承認を得た後に反映される。",
    "帳票は月次で出力し、五年間保管する。",
    "性能要件として、検索の応答は三秒以内とする。",
    "外部システムとの連携はファイル転送で行う。",
    "権限は部署と役職の組み合わせで決定する。",
    "入力内容に不備があるときは登録を受け付けない。",
    "試験は単体、結合、総合の順に実施する。",
    "移行作業は稼働開始の前週末に行う予定である。",
    "保守窓口の受付時間は平日の九時から十七時までとする。",
    "変更履歴は改版のたびに巻末へ追記する。",
    "在庫数が基準を下回ると発注候補として一覧に表示される。",
    "請求書は締め日の翌営業日に発行する。",
    "監査のため、すべての更新操作を記録する。",
    "画面の表示項目は利用者の権限に応じて切り替わる。",
    "見積の有効期限は発行日から三十日間とする。",
    "The interface specification is maintained by the platform team.",
    "Version 2 replaces the nightly batch interface with an API.",
    "All timestamps are stored in UTC and shown in local time.",
    "Requests that exceed the rate limit are rejected with an error.",
    "納品先が複数ある場合は明細ごとに指定できる。",
    "消費税は明細単位で計算し、端数は切り捨てる。",
    "パスワードは九十日ごとに変更を求める。",
    "バックアップは日次で取得し、遠隔地に保管する。",
    "検収が完了した時点で売上を計上する。",
    "未承認の伝票は翌月へ繰り越すことができない。",
    "操作手順の詳細は別冊の利用者マニュアルを参照する。",
    "コード体系は既存システムのものを踏襲する。",
]
HEADINGS = ["概要", "適用範囲", "機能要件", "非機能要件", "運用方針", "データ項目", "画面仕様", "処理の流れ", "制約事項", "移行計画", "試験方針", "用語の定義"]
DOC_TITLES = ["受発注システム基本設計書", "在庫管理業務仕様書", "月次報告書", "システム移行計画書", "運用手順書", "要件定義書", "試験結果報告書", "見積仕様書"]
NOTES = ["※金額は税抜で表示する。", "※数量の単位は個とする。", "注：網掛けの項目は必須である。", "※実績は月末時点の値を示す。", "注：コードは半角英数字で入力する。", "※空欄は該当なしを意味する。"]


def norm(text):
    """A text as it is compared: NFKC, without white space."""
    return "".join(unicodedata.normalize("NFKC", text or "").split())


def money(rng, low=100, high=980000):
    return f"{rng.randrange(low, high):,}"


def value(rng, kind, n):
    """A cell value of `kind` for record `n` (from 0)."""
    if kind.startswith("code:"):
        return f"{kind[5:]}-{rng.randrange(100, 999)}{n % 10}"
    if kind == "no":
        return str(n + 1)
    if kind == "int":
        return str(rng.randrange(1, 500))
    if kind == "money":
        return money(rng)
    if kind == "date":
        return f"2026/{rng.randrange(1, 13):02}/{rng.randrange(1, 29):02}"
    if kind == "percent":
        return f"{rng.randrange(1, 1000) / 10:.1f}%"
    if kind == "flag":
        return rng.choice(["○", "×", "○", "－"])
    pool = {
        "company": COMPANIES, "person": PEOPLE, "item": ITEMS, "dept": DEPTS, "status": STATUSES,
        "screen": SCREENS, "field": FIELDS, "type": TYPES, "remark": REMARKS, "long": LONG, "region": REGIONS,
    }[kind]
    return rng.choice(pool)


# (title, [(heading, kind)]): the first column after an optional No names the record.
DOMAINS = [
    ("受注一覧", [("受注番号", "code:ORD"), ("顧客名", "company"), ("品名", "item"), ("数量", "int"), ("単価", "money"), ("納期", "date"), ("状況", "status")]),
    ("在庫一覧", [("品番", "code:P"), ("品名", "item"), ("在庫数", "int"), ("発注点", "int"), ("単価", "money"), ("保管場所", "region")]),
    ("社員名簿", [("社員番号", "code:E"), ("氏名", "person"), ("所属", "dept"), ("入社日", "date"), ("内線", "int")]),
    ("項目定義", [("項目名", "field"), ("型", "type"), ("必須", "flag"), ("桁数", "int"), ("備考", "remark")]),
    ("課題管理表", [("課題番号", "code:Q"), ("内容", "remark"), ("担当", "person"), ("期限", "date"), ("状況", "status")]),
    ("画面一覧", [("画面ID", "code:SC"), ("画面名", "screen"), ("担当部署", "dept"), ("進捗率", "percent"), ("状況", "status")]),
    ("取引先一覧", [("取引先コード", "code:C"), ("取引先名", "company"), ("担当者", "person"), ("取引額", "money"), ("開始日", "date")]),
    ("Order list", [("Order ID", "code:SO"), ("Customer", "company"), ("Qty", "int"), ("Amount", "money"), ("Due", "date")]),
]


def unique_values(rng, kind, count):
    """`count` values of `kind`, each different where the pool allows."""
    seen, out = set(), []
    for n in range(count):
        for _ in range(20):
            v = value(rng, kind, n)
            if v not in seen:
                break
        seen.add(v)
        out.append(v)
    return out


def make_table(rng, kind, max_cols=7, max_rows=12, min_rows=3):
    title, columns = rng.choice(DOMAINS)
    note = rng.choice(NOTES) if rng.random() < 0.4 else None
    table = {"kind": kind, "title": title if rng.random() < 0.8 else None, "note": note, "merges": []}
    rows = rng.randrange(min_rows, max_rows + 1)

    if kind in ("simple", "sparse", "totals", "longtext"):
        count = rng.randrange(3, min(max_cols, len(columns)) + 1)
        picked = [columns[0]] + sorted(rng.sample(columns[1:], count - 1), key=columns.index)
        if kind == "totals" and not any(k in ("int", "money") for _, k in picked[1:]):
            picked[-1] = ("金額", "money")
        if kind == "longtext":
            picked = picked[: max(2, min(3, max_cols - 1))] + [("説明", "long")]
        numbered = rng.random() < 0.5 and len(picked) < max_cols
        if numbered:
            picked = [("No", "no")] + picked
        cols = [unique_values(rng, k, rows) if i <= int(numbered) else [value(rng, k, n) for n in range(rows)] for i, (_, k) in enumerate(picked)]
        grid = [[h for h, _ in picked]] + [[cols[c][r] for c in range(len(picked))] for r in range(rows)]
        if kind == "sparse":
            for row in grid[1:]:
                for c in range(int(numbered) + 1, len(picked)):
                    if rng.random() < 0.35:
                        row[c] = ""
        if kind == "totals":
            first = next(i for i, (_, k) in enumerate(picked) if i > int(numbered) and k in ("int", "money"))
            total = ["合計"] + [""] * (len(picked) - 1)
            for c in range(first, len(picked)):
                if picked[c][1] in ("int", "money"):
                    total[c] = f"{sum(int(row[c].replace(',', '')) for row in grid[1:]):,}"
            grid.append(total)
            if first > 1:
                table["merges"].append([len(grid) - 1, 0, 1, first])
        table.update(grid=grid, header_rows=1, key_cols=int(numbered) + 1)
        table["kinds"] = [k for _, k in picked]

    elif kind == "grouped":
        groups = rng.sample([("上期", ["計画", "実績"]), ("下期", ["計画", "実績"]), ("前年度", ["件数", "金額"]), ("今年度", ["件数", "金額"]), ("第1四半期", ["4月", "5月", "6月"]), ("評価", ["品質", "納期", "価格"])], rng.randrange(2, 4))
        lead = rng.choice([[("部門", "dept")], [("No", "no"), ("取引先名", "company")], [("品名", "item")], [("地域", "region")]])
        while len(lead) + sum(len(s) for _, s in groups) > max_cols and len(groups) > 1:
            groups.pop()
        top = [h for h, _ in lead]
        second = [""] * len(lead)
        for c in range(len(lead)):
            table["merges"].append([0, c, 2, 1])
        for name, subs in groups:
            table["merges"].append([0, len(top), 1, len(subs)])
            top += [name] + [""] * (len(subs) - 1)
            second += subs
        rows = min(rows, 8)
        lead_values = [unique_values(rng, k, rows) for _, k in lead]
        grid = [top, second] + [[lv[r] for lv in lead_values] + [str(rng.randrange(10, 990)) for _ in range(len(top) - len(lead))] for r in range(rows)]
        table.update(grid=grid, header_rows=2, key_cols=len(lead))

    elif kind == "rowgroup":
        heads = ["区分", "項目", "数量", "金額", "備考"][: max(3, min(5, max_cols))]
        grid, at = [heads], 1
        for group in rng.sample(DEPTS, rng.randrange(2, 4)):
            size = rng.randrange(2, 4)
            names = rng.sample(ITEMS, size)
            if size > 1:
                table["merges"].append([at, 0, size, 1])
            for n in range(size):
                row = [group if n == 0 else "", names[n], str(rng.randrange(1, 300)), money(rng), rng.choice(REMARKS + ["", ""])]
                grid.append(row[: len(heads)])
            at += size
        table.update(grid=grid, header_rows=1, key_cols=2)

    elif kind == "form":
        pairs = [("文書番号", f"DOC-{rng.randrange(1000, 9999)}"), ("作成日", value(rng, "date", 0)), ("作成者", rng.choice(PEOPLE)), ("部署", rng.choice(DEPTS)), ("件名", rng.choice(DOC_TITLES)), ("取引先", rng.choice(COMPANIES)), ("承認者", rng.choice(PEOPLE)), ("版数", f"{rng.randrange(1, 9)}.{rng.randrange(0, 9)}")]
        wide = rng.random() < 0.5 and max_cols >= 4
        pairs = rng.sample(pairs, rng.choice([4, 6]) if wide else rng.randrange(3, 7))
        if wide:
            grid = [[pairs[i][0], pairs[i][1], pairs[i + 1][0], pairs[i + 1][1]] for i in range(0, len(pairs), 2)]
        else:
            grid = [[k, v] for k, v in pairs]
        table.update(grid=grid, header_rows=0, key_cols=None, title=None)

    elif kind == "matrix":
        across = MONTHS[: rng.randrange(max_cols - 4, max_cols) if max_cols > 7 else rng.randrange(2, min(7, max_cols))]
        down = rng.sample(REGIONS + DEPTS, min(rows, 8))
        grid = [[rng.choice(["地域", "部門", "区分"])] + across] + [[name] + [str(rng.randrange(10, 9999)) for _ in across] for name in down]
        table.update(grid=grid, header_rows=1, key_cols=1)
    else:
        raise ValueError(kind)
    return table


TABLE_KINDS = ["simple", "grouped", "rowgroup", "totals", "form", "sparse", "matrix", "longtext"]


def covered(table):
    """The cells merges cover, besides the first of each."""
    out = set()
    for r, c, rs, cs in table["merges"]:
        out |= {(r + i, c + j) for i in range(rs) for j in range(cs)} - {(r, c)}
    return out


def paragraphs(rng, count, low=2, high=4, pool=None):
    """`count` paragraphs of sentences, no sentence twice."""
    pool = list(pool or SENTENCES)
    rng.shuffle(pool)
    out = []
    for _ in range(count):
        size = rng.randrange(low, high + 1)
        if len(pool) < size:
            break
        picked = [pool.pop() for _ in range(size)]
        out.append("".join(t + (" " if ord(t[0]) < 128 else "") for t in picked).strip())
    return out
