"""The words and tables of the hold-out PDF corpus.

Nothing here is shared with corpus_common.py: other fields of work, longer
and more varied texts, and tables built other ways (three rows of headings,
rows that head a section, two levels of row groups with subtotals, cells of
several lines, statements with negative amounts, a roster of narrow
columns, a check list, an application form, a cross table, a bill).

A table is the dict corpus_common.py describes, with these besides:

    aligns    for each column: l, r or c
    unit      a line set at the right above it ("（単位：千円）"), or None
    below     True where the title stands under the table
    unjudged  measures the record does not settle for this table
"""

HOSPITALS = ["みどり総合病院", "城北医療センター", "あさひ小児クリニック", "南町リハビリテーション病院", "県立こども病院", "湾岸記念病院", "桜台内科医院", "西山整形外科"]
SCHOOLS = ["若葉小学校", "東陵中学校", "緑ケ丘高等学校", "市立第三中学校", "附属幼稚園", "港北特別支援学校", "青嵐学園", "北部給食センター"]
CITIES = ["札幌市", "仙台市", "さいたま市", "横浜市", "新潟市", "静岡市", "名古屋市", "京都市", "堺市", "神戸市", "岡山市", "広島市", "北九州市", "熊本市", "那覇市", "金沢市"]
SURNAMES = ["大野", "藤原", "石川", "松本", "井上", "木村", "林", "清水", "山崎", "森", "池田", "橋本", "阿部", "石井", "前田", "小川", "岡田", "長谷川", "村上", "近藤", "坂本", "遠藤", "青木", "西村"]
GIVEN = ["一郎", "和子", "悠真", "陽菜", "隆", "千尋", "拓海", "さくら", "修", "真由美", "蓮", "葵", "健太郎", "美穂", "大地", "結衣"]
EQUIPMENT = ["空調機 AHU-3", "冷却塔 CT-1", "受変電設備", "非常用発電機", "給水ポンプ P-12", "昇降機 2号機", "ボイラー B-2", "排水処理装置", "コンプレッサー C-7", "搬送コンベヤ L4", "自動火災報知設備", "無停電電源装置", "照明制御盤", "クレーン 5t", "集塵機 DC-2", "純水製造装置", "冷凍機 R-1", "監視カメラ設備"]
PARTS = ["Vベルト", "軸受", "メカニカルシール", "エアフィルタ", "潤滑油", "電磁接触器", "蓄電池", "ガスケット", "温度調節計", "圧力計", "ストレーナ", "インバータ", "リミットスイッチ", "Oリング", "ヒューズ", "制御リレー"]
WARDS = ["内科病棟", "外科病棟", "小児科", "救急外来", "手術室", "放射線科", "薬剤部", "検査科", "栄養管理室", "医事課", "地域連携室", "透析センター"]
SUBJECTS = ["国語", "算数", "理科", "社会", "英語", "音楽", "図画工作", "体育", "家庭", "道徳", "総合学習", "情報"]
ROOMS = ["101号室", "203号室", "305号室", "402号室", "501号室", "1階店舗A", "2階事務所", "地下倉庫", "屋上機械室", "管理人室"]
SITES = ["札幌工場", "仙台物流センター", "川崎事業所", "浜松工場", "名古屋支社", "大阪本社", "神戸港倉庫", "広島営業所", "福岡配送センター", "熊本工場"]
ACCOUNTS = ["売上高", "売上原価", "販売費及び一般管理費", "人件費", "減価償却費", "広告宣伝費", "旅費交通費", "水道光熱費", "支払手数料", "研究開発費", "受取利息", "支払利息", "修繕費", "賃借料", "通信費", "消耗品費"]
GOODS = ["A4コピー用紙 500枚", "トナーカートリッジ(黒)", "LED直管ランプ 40形", "養生テープ 50mm×25m", "ニトリル手袋 Mサイズ", "消毒用アルコール 5L", "段ボール箱 120サイズ", "結束バンド 300mm", "防塵マスク DS2", "作業用ヘルメット", "単三形アルカリ乾電池 20本", "ラベルシール 24面", "ストレッチフィルム 500mm", "台車 300kg用", "安全靴 26.0cm", "保存用ファイル A4-S"]
UNITS = ["箱", "本", "式", "台", "個", "セット", "巻", "枚", "缶", "袋"]
TASKS = ["外観の目視点検", "絶縁抵抗の測定", "異音・振動の確認", "フィルタの清掃", "潤滑油の補給", "締付けトルクの確認", "警報試験の実施", "漏えいの有無", "計器指示値の記録", "非常停止の動作確認", "バッテリ電圧の測定", "接地抵抗の測定", "排水経路の清掃", "表示灯の点灯確認"]
CRITERIA = ["損傷・変形がないこと", "1MΩ以上であること", "基準値±5%以内", "目詰まりがないこと", "規定量を満たすこと", "緩みがないこと", "正常に鳴動すること", "漏れが認められないこと", "定格の範囲内", "3秒以内に停止すること", "12.0V以上", "100Ω以下"]
ROLES = ["施設管理者", "看護師長", "教務主任", "安全衛生委員", "設備担当", "経理担当", "倉庫責任者", "品質保証部長", "総務課長", "情報管理者"]
SHIFTS = ["日", "夜", "早", "遅", "休", "明", "有"]
WEEKDAYS = "月火水木金土日"

TITLES = ["設備保全年間計画書", "院内感染対策マニュアル", "学校施設点検報告書", "賃貸借物件管理規程", "就業規則（抜粋）", "物流センター作業標準書", "防災訓練実施要領", "個人情報取扱手順書", "年度事業報告書", "安全衛生委員会議事録", "工事完了報告書", "購買管理規程", "Facility Maintenance Handbook", "Incident Response Guide"]
HEAD_WORDS = ["目的", "定義", "対象設備", "点検の周期", "実施体制", "記録の保管", "異常時の対応", "教育訓練", "費用の負担", "立入りの制限", "改廃", "届出の方法", "責任者の任務", "緊急連絡網", "報告の期限", "委託先の管理", "監査", "附則"]
EN_HEADS = ["Scope", "Definitions", "Roles and Responsibilities", "Inspection Schedule", "Escalation", "Record Keeping", "Training", "Change Control", "Exceptions", "References"]

SENTENCES = [
    "この規程は、当法人が管理する建物および付帯設備の保全に関し、必要な事項を定めることを目的とする。",
    "点検は、別表に掲げる周期に従い、あらかじめ指名された担当者が実施しなければならない。",
    "担当者は、点検の結果を所定の様式に記録し、実施した日から7日以内に施設管理者へ提出する。",
    "異常を発見したときは、直ちに運転を停止し、周囲の安全を確保したうえで責任者に連絡する。",
    "修繕に要する費用が50万円を超える場合は、事前に稟議を行い、理事長の決裁を受けるものとする。",
    "記録は、紙または電子データのいずれかの方法により、5年間（法定の定めがあるものはその期間）保管する。",
    "委託先を選定するにあたっては、過去3年間の実績、有資格者の数および緊急時の対応体制を評価する。",
    "夜間（22時から翌朝5時まで）の作業は、原則として2名以上で行い、単独での高所作業を禁止する。",
    "新たに配属された職員は、配属の日から30日以内に所定の安全教育（計6時間）を受講しなければならない。",
    "来訪者は受付で入館証の交付を受け、退館するまで見える位置に着用する。",
    "訓練は年2回（原則として6月と11月）実施し、うち1回は夜間を想定したものとする。",
    "薬品の保管庫は常時施錠し、鍵の貸出しは管理簿に記入したうえで行う。",
    "感染が疑われる患者を受け入れる際は、専用の動線を使用し、対応した職員の氏名を記録する。",
    "児童の欠席が3日以上続くときは、学級担任が保護者に連絡を取り、状況を確認する。",
    "賃料の支払いが2か月以上遅れた場合、貸主は書面により催告したうえで契約を解除することができる。",
    "入居者は、退去の1か月前までに、所定の届出書を管理会社へ提出しなければならない。",
    "フォークリフトの運転は、技能講習を修了し、事業者から指名を受けた者に限る。",
    "出荷前の検品は、数量、品番およびロット番号の3点について、伝票と現品を照合して行う。",
    "保冷品は、入荷から30分以内に所定の温度帯（2℃～8℃）の区画へ移動させる。",
    "個人データを外部へ持ち出すときは、暗号化を施し、情報管理者の承認を得なければならない。",
    "アクセス権は、異動または退職の事実が生じた日の翌営業日までに変更もしくは削除する。",
    "時間外労働は、所属長の事前の命令に基づき、1か月45時間を上限として行う。",
    "年次有給休暇は、採用の日から6か月間継続して勤務し、全労働日の8割以上出勤した者に与える。",
    "工事の施工者は、着手の14日前までに施工計画書を提出し、監督員の承諾を受ける。",
    "検査に合格しなかった部分については、施工者の負担において速やかに手直しを行う。",
    "発注は、3社以上から見積書を徴したうえで、価格、納期および品質を比較して決定する。",
    "予算を超過するおそれがあるときは、その理由と見込額を記した書面を経理担当へ提出する。",
    "本要領に定めのない事項は、関係法令および当法人の他の規程の定めるところによる。",
    "委員会は毎月第2水曜日に開催し、委員の過半数の出席をもって成立する。",
    "議事録は、開催後10日以内に作成し、出席者全員の確認を受けたのち全職員に公開する。",
    "停電が発生したときは、非常用発電機が40秒以内に起動することを確認する。",
    "避難経路には物品を置いてはならず、防火戸の前は常に1.2m以上の空間を確保する。",
    "The facility manager reviews every inspection report within five business days of submission.",
    "Any deviation from the approved schedule must be recorded together with its reason and the new target date.",
    "Contractors are required to attend a 30-minute safety briefing before entering the plant area.",
    "Spare parts with a lead time of more than eight weeks are kept in stock at all times.",
    "A near miss is reported in the same way as an accident, but no personal names are recorded.",
    "The guide is revised once a year, or earlier when the applicable regulations change.",
    "Emergency contacts are tested quarterly by calling each number on the list.",
    "Temperature logs are downloaded every Monday and archived on the shared drive.",
]
SHORT_ITEMS = [
    "点検記録の様式を改定する", "委託契約の更新時期を確認する", "予備品の在庫を月末に棚卸しする", "夜間の連絡先を掲示する", "避難経路図を各階に掲出する",
    "新任者へ鍵の取扱いを説明する", "消火器の使用期限を調べる", "来訪者名簿を3年間保管する", "保冷庫の温度を1日2回記録する", "台車の車輪を週1回点検する",
    "有資格者の名簿を年度初めに更新する", "廃棄物は種類ごとに分別して保管する", "薬品の受払いを管理簿に記入する", "足場の組立ては作業主任者が指揮する",
]
LONG_ITEMS = [
    "点検の結果、基準値を外れた項目があったときは、原因を調査し、是正の内容と完了の日付を報告書に記載する。",
    "受託者は、作業の開始前に従事者の名簿と資格証の写しを提出し、変更が生じた場合は速やかに届け出る。",
    "保管期間を過ぎた記録は、情報管理者の立会いのもとで裁断または溶解の方法により廃棄する。",
    "訓練に参加できなかった者に対しては、実施後1か月以内に同等の内容の補講を行う。",
    "貸与した鍵を紛失したときは、直ちに届け出るとともに、錠の交換に要する実費を負担する。",
    "停電を伴う作業は、関係する部署へ7日前までに通知し、影響を受ける機器の一覧を添付する。",
    "検品で数量の不足が見つかった場合は、写真を撮影したうえで、入荷の当日中に仕入先へ連絡する。",
    "Requests for access outside working hours are submitted to the security desk at least one day in advance.",
]
TERMS = [
    ("保全", "設備の機能を維持し、または回復させるために行うすべての活動をいう。"),
    ("定期点検", "あらかじめ定めた周期に従って行う点検をいい、日常点検を含まない。"),
    ("重要設備", "停止した場合に人命または事業の継続に重大な影響を及ぼす設備をいう。"),
    ("委託先", "当法人との契約に基づき、保全業務の全部または一部を行う事業者をいう。"),
    ("是正処置", "不適合の原因を取り除き、再発を防止するために講ずる措置をいう。"),
    ("管理区域", "立入りに許可を要する区域として施設管理者が指定した範囲をいう。"),
    ("入居者", "賃貸借契約に基づき当該物件を使用する者およびその同居人をいう。"),
    ("個人データ", "検索できるように体系的に構成された個人情報をいう。"),
    ("Near miss", "an event that could have caused harm but did not."),
    ("Lead time", "the number of days between an order and its delivery."),
]
QUESTIONS = [
    ("点検の周期を変更したいときは、どうすればよいですか。", "変更の理由を記した申請書を施設管理者へ提出し、委員会の承認を受けてください。"),
    ("夜間に異常を見つけた場合の連絡先はどこですか。", "守衛室（内線 2110）へ連絡してください。守衛が当番の設備担当を呼び出します。"),
    ("記録を電子データで保管してもかまいませんか。", "かまいません。ただし、改ざんを防ぐため、承認後の記録は読み取り専用とします。"),
    ("委託先が再委託をすることはできますか。", "事前に書面で承諾を得た場合に限り、業務の一部を再委託することができます。"),
    ("鍵をなくしたときの費用は誰が負担しますか。", "原則として紛失した本人の負担となります。業務中の事故による場合は別途協議します。"),
    ("訓練を欠席した場合はどうなりますか。", "1か月以内に補講を受けてください。補講の日程は総務課から個別に連絡します。"),
]
ADDRESSEES = [
    ["株式会社みなみ設備工業", "代表取締役 大野 一郎 様"],
    ["医療法人城北会 城北医療センター", "事務長 藤原 和子 様"],
    ["緑ケ丘高等学校", "校長 石川 修 様"],
    ["関係各位"],
    ["入居者の皆様"],
    ["湾岸物流株式会社 川崎事業所", "所長 松本 隆 様", "（写し）安全衛生委員会 御中"],
]
SENDERS = [
    ["青嵐学園 施設管理課", "課長 井上 真由美", "電話 045-555-0142（直通）"],
    ["みどり総合病院 総務部", "部長 木村 健太郎"],
    ["東都ビル管理株式会社", "〒231-0023 横浜市中区山下町25番地", "担当 林 千尋 TEL 045-555-0188"],
    ["安全衛生委員会", "委員長 清水 拓海"],
]
LETTER_TITLES = ["定期点検の実施について（お知らせ）", "停電を伴う電気設備工事のご案内", "防災訓練への参加のお願い", "契約更新手続きのご案内", "駐車場の利用方法の変更について", "年末年始の受付時間のお知らせ", "安全衛生委員会の開催について（通知）"]
GREETINGS = ["時下ますますご清栄のこととお慶び申し上げます。", "平素は格別のご高配を賜り、厚く御礼申し上げます。", "日頃より当施設の運営にご理解とご協力をいただき、誠にありがとうございます。"]
CLOSINGS = ["ご不明の点は、下記の担当までお問い合わせください。", "ご多用のところ恐れ入りますが、何とぞご協力くださいますようお願い申し上げます。", "皆様にはご不便をおかけしますが、ご理解のほどよろしくお願いいたします。"]
RECORD_ITEMS = [
    ("日時", ["令和8年6月14日（日）午前9時から正午まで", "2026年11月7日（土）13:00～16:30", "令和8年12月29日（火）から令和9年1月3日（日）まで"]),
    ("場所", ["本館1階 多目的ホール", "第2駐車場および屋外通路", "各棟の共用部分（廊下・階段・エントランス）"]),
    ("対象", ["全職員（非常勤を含む）", "3号棟および4号棟の入居者", "設備担当者および委託先の作業責任者"]),
    ("持ち物", ["筆記用具、上履き、入館証", "特になし", "ヘルメット、安全靴、保護手袋"]),
    ("問合せ先", ["総務課 内線 3021", "管理事務所 電話 045-555-0188（平日9時～17時）", "施設管理課 facility@example.ed.jp"]),
    ("その他", ["雨天の場合は翌週に順延します。", "作業中はエレベーターを使用できません。", "駐車場に限りがあるため、公共交通機関をご利用ください。"]),
]
NOTES = ["（注）金額には消費税を含まない。", "注1 周期の「M」は月、「Y」は年を表す。", "＊印は法定点検を示す。", "出典：施設管理課調べ（令和8年3月末現在）", "備考 ▲は減少を示す。", "Note: figures are rounded to the nearest thousand.", "（注）空欄は対象外であることを示す。"]
TABLE_TITLES = ["年間点検計画", "修繕費の実績", "部署別の職員数", "設備台帳", "勤務割当表", "点検チェックリスト", "損益の比較", "消耗品の払出し状況", "月別の入居率", "研修の受講状況", "Maintenance summary", "Open issues by site"]
WATERMARKS = ["社外秘", "DRAFT", "写し", "CONFIDENTIAL", "回覧"]


def person(rng):
    return f"{rng.choice(SURNAMES)} {rng.choice(GIVEN)}"


def era_date(rng):
    return f"令和{rng.randrange(6, 10)}年{rng.randrange(1, 13)}月{rng.randrange(1, 29)}日"


def amount(rng, low=1200, high=4800000):
    return f"{rng.randrange(low, high):,}"


def signed(rng, style, low=-900000, high=2400000):
    """An amount that may be negative, written the way `style` writes it."""
    n = rng.randrange(low, high)
    if n >= 0:
        return f"{n:,}"
    return {"tri": f"▲{-n:,}", "paren": f"({-n:,})", "minus": f"-{-n:,}", "tri2": f"△{-n:,}"}[style]


# ---------------------------------------------------------------------------
# Tables
# ---------------------------------------------------------------------------


def _finish(rng, table, title=True):
    table.setdefault("merges", [])
    table.setdefault("unit", None)
    table.setdefault("unjudged", [])
    table["title"] = rng.choice(TABLE_TITLES) if title and rng.random() < 0.8 else None
    table["note"] = rng.choice(NOTES) if rng.random() < 0.4 else None
    table["below"] = bool(table["title"]) and rng.random() < 0.3
    return table


def sections(rng):
    """Rows that head a section run across the whole table."""
    heads = ["項目", "仕様・内容", "数量", "単位", "備考"][: rng.randrange(3, 6)]
    grid, merges = [heads], []
    groups = rng.sample(["電気設備", "空調・換気設備", "給排水衛生設備", "昇降機設備", "消防用設備", "建築（内装）", "外構"], rng.randrange(2, 5))
    mark = rng.choice(["■ ", "【", "", "◆"])
    for group in groups:
        merges.append([len(grid), 0, 1, len(heads)])
        grid.append([(mark + group + ("】" if mark == "【" else ""))] + [""] * (len(heads) - 1))
        for name in rng.sample(EQUIPMENT, rng.randrange(2, 5)):
            row = [name, rng.choice(CRITERIA), str(rng.randrange(1, 40)), rng.choice(UNITS), rng.choice(["", "", "法定", "要見積", "夜間作業"])]
            grid.append(row[: len(heads)])
    return _finish(rng, {"kind": "sections", "grid": grid, "merges": merges, "header_rows": 1, "key_cols": None, "aligns": ["l", "l", "r", "c", "l"][: len(heads)], "unjudged": ["row_headers", "header_links"]})


def multilevel(rng):
    """Three rows of column headings."""
    years = rng.sample(["2024年度", "2025年度", "2026年度", "令和7年度", "令和8年度"], 2)
    halves = rng.choice([["上期", "下期"], ["前半", "後半"], ["国内", "海外"]])
    leaves = rng.choice([["計画", "実績"], ["件数", "金額"], ["予算", "決算"]])
    lead = rng.choice(["拠点", "部署", "科目"])
    tail = rng.random() < 0.5
    top, mid, low, merges = [lead], [""], [""], [[0, 0, 3, 1]]
    for year in years:
        merges.append([0, len(top), 1, 4])
        for half in halves:
            merges.append([1, len(top), 1, 2])
            for n, leaf in enumerate(leaves):
                top.append(year if half == halves[0] and n == 0 else "")
                mid.append(half if n == 0 else "")
                low.append(leaf)
    if tail:
        merges.append([0, len(top), 3, 1])
        top.append(rng.choice(["増減率", "達成率", "備考"]))
        mid.append("")
        low.append("")
    names = rng.sample({"拠点": SITES, "部署": WARDS, "科目": ACCOUNTS}[lead], rng.randrange(3, 8))
    grid = [top, mid, low]
    for name in names:
        row = [name] + [f"{rng.randrange(20, 98000):,}" for _ in range(8)]
        if tail:
            row.append(f"{rng.uniform(-25, 40):+.1f}%" if top[-1] != "備考" else rng.choice(["", "速報値", "監査前"]))
        grid.append(row)
    return _finish(rng, {"kind": "multilevel", "grid": grid, "merges": merges, "header_rows": 3, "key_cols": 1, "aligns": ["l"] + ["r"] * 8 + (["r" if top[-1] != "備考" else "l"] if tail else [])})


def rowgroup2(rng):
    """Two levels of groups down the left, a subtotal under each of the
    first level and a grand total at the foot."""
    heads = ["大分類", "中分類", "品目", "数量", "金額"]
    grid, merges = [heads], []
    majors = rng.sample(["建物", "設備", "備品", "車両", "ソフトウェア"], rng.randrange(2, 4))
    sub_label, total_label = rng.choice([("小計", "総計"), ("計", "合計"), ("小計", "合計")])
    grand_q = grand_a = 0
    for major in majors:
        start = len(grid)
        sub_q = sub_a = 0
        for minor in rng.sample(["新規取得", "更新", "修繕", "リース", "撤去"], rng.randrange(1, 4)):
            size = rng.randrange(1, 4)
            if size > 1:
                merges.append([len(grid), 1, size, 1])
            for n, item in enumerate(rng.sample(EQUIPMENT + PARTS, size)):
                q, a = rng.randrange(1, 60), rng.randrange(8000, 3200000)
                sub_q, sub_a = sub_q + q, sub_a + a
                grid.append([major if len(grid) == start else "", minor if n == 0 else "", item, str(q), f"{a:,}"])
        merges.append([len(grid), 1, 1, 2])
        grid.append(["", sub_label, "", str(sub_q), f"{sub_a:,}"])
        merges.append([start, 0, len(grid) - start, 1])
        grand_q, grand_a = grand_q + sub_q, grand_a + sub_a
    merges.append([len(grid), 0, 1, 3])
    grid.append([total_label, "", "", str(grand_q), f"{grand_a:,}"])
    return _finish(rng, {"kind": "rowgroup2", "grid": grid, "merges": sorted(merges), "header_rows": 1, "key_cols": 3, "aligns": ["l", "l", "l", "r", "r"], "unjudged": ["row_headers"]})


def multiline(rng):
    """Cells of several lines: a list in a cell, and long texts that wrap."""
    heads = ["設備", "点検の内容", "周期", "留意事項"]
    grid = [heads]
    for name in rng.sample(EQUIPMENT, rng.randrange(3, 6)):
        tasks = rng.sample(TASKS, rng.randrange(2, 4))
        mark = rng.choice(["・", "(%d) ", "- "])
        listed = "\n".join((mark % (n + 1) if "%d" in mark else mark) + task for n, task in enumerate(tasks))
        grid.append([name, listed, rng.choice(["1M", "3M", "6M", "1Y", "毎日", "週1回"]), rng.choice(LONG_ITEMS + ["", ""])])
    return _finish(rng, {"kind": "multiline", "grid": grid, "header_rows": 1, "key_cols": 1, "aligns": ["l", "l", "c", "l"]})


def numeric(rng):
    """A statement: accounts stood in under their groups, negative amounts
    written with a sign of the trade, and a heading of two lines."""
    style = rng.choice(["tri", "paren", "minus", "tri2"])
    two = rng.random() < 0.5
    heads = ["科目", "前期", "当期", "増減", "増減率"]
    if two:
        heads = ["科目", "第11期\n(2025年3月期)", "第12期\n(2026年3月期)", "増減", "増減率\n(%)"]
    grid = [heads]
    for group in rng.sample(["Ⅰ 営業収益", "Ⅱ 営業費用", "Ⅲ 営業外収益", "Ⅳ 営業外費用", "Ⅴ 特別損益"], rng.randrange(2, 4)):
        grid.append([group, "", "", "", ""])
        total_a = total_b = 0
        for account in rng.sample(ACCOUNTS, rng.randrange(2, 5)):
            a, b = rng.randrange(900, 880000), rng.randrange(900, 880000)
            total_a, total_b = total_a + a, total_b + b
            d = b - a
            delta = f"{d:,}" if d >= 0 else {"tri": f"▲{-d:,}", "paren": f"({-d:,})", "minus": f"-{-d:,}", "tri2": f"△{-d:,}"}[style]
            rate = f"{d / a * 100:.1f}" if abs(d / a) < 9 else "―"
            grid.append(["　" + account, f"{a:,}", f"{b:,}", delta, rate.replace("-", "▲" if style.startswith("tri") else "-")])
        d = total_b - total_a
        grid.append(["　" + group[2:] + "合計", f"{total_a:,}", f"{total_b:,}", f"{d:,}" if d >= 0 else {"tri": f"▲{-d:,}", "paren": f"({-d:,})", "minus": f"-{-d:,}", "tri2": f"△{-d:,}"}[style], ""])
    table = {"kind": "numeric", "grid": grid, "header_rows": 1, "key_cols": 1, "aligns": ["l", "r", "r", "r", "r"], "unit": rng.choice(["（単位：千円）", "(単位:百万円)", "単位：円", None])}
    return _finish(rng, table)


def wide(rng):
    """A roster: a name and many narrow columns under a month, its days
    and their weekdays; most cells hold one letter or nothing."""
    days = rng.choice([14, 16, 20, 24, 31])
    month = f"{rng.choice([2026, 2027])}年{rng.randrange(1, 13)}月"
    offset = rng.randrange(7)
    top = ["氏名", month] + [""] * (days - 1)
    mid = [""] + [str(d + 1) for d in range(days)]
    low = [""] + [WEEKDAYS[(d + offset) % 7] for d in range(days)]
    grid, merges = [top, mid, low], [[0, 0, 3, 1], [0, 1, 1, days]]
    letters = rng.choice([SHIFTS, ["○", "", "", "△"], ["A", "B", "C", "", "休"]])
    names = []
    while len(names) < rng.randrange(4, 10):
        name = person(rng)
        if name not in names:
            names.append(name)
    for name in names:
        grid.append([name] + [rng.choice(letters) for _ in range(days)])
    return _finish(rng, {"kind": "wide", "grid": grid, "merges": merges, "header_rows": 3, "key_cols": 1, "aligns": ["l"] + ["c"] * days})


def checklist(rng):
    """A check list: a judgement of one sign, and a column left empty for
    a seal."""
    seal = rng.random() < 0.6
    heads = ["No.", "点検項目", "判定基準", "結果"] + (["確認印"] if seal else []) + ["備考"]
    grid = [heads]
    for n, task in enumerate(rng.sample(TASKS, rng.randrange(5, 11))):
        row = [str(n + 1), task, rng.choice(CRITERIA), rng.choice(["○", "○", "○", "×", "―", "レ", ""])] + ([""] if seal else []) + [rng.choice(["", "", "", "次回交換", "部品手配中", "経過観察"])]
        grid.append(row)
    return _finish(rng, {"kind": "checklist", "grid": grid, "header_rows": 1, "key_cols": 2, "aligns": ["c", "l", "l", "c"] + (["c"] if seal else []) + ["l"]})


def appform(rng):
    """An application form: labels and values in four columns, values
    running over two or three of them."""
    grid, merges = [], []

    def wide_row(label, value):
        merges.append([len(grid), 1, 1, 3])
        grid.append([label, value, "", ""])

    def pair_row(a, av, b, bv):
        grid.append([a, av, b, bv])

    rows = [
        lambda: pair_row("申請日", era_date(rng), "受付番号", f"第{rng.randrange(100, 9999)}号"),
        lambda: wide_row("申請者氏名", person(rng)),
        lambda: pair_row("所属", rng.choice(WARDS), "内線", str(rng.randrange(1000, 9999))),
        lambda: wide_row("使用場所", rng.choice(ROOMS) + "（" + rng.choice(SITES) + "）"),
        lambda: wide_row("期間", f"{era_date(rng)}から{rng.randrange(2, 30)}日間"),
        lambda: pair_row("区分", rng.choice(["新規", "継続", "変更", "取消"]), "緊急度", rng.choice(["通常", "至急", "当日"])),
        lambda: wide_row("理由", rng.choice(LONG_ITEMS)),
        lambda: wide_row("添付書類", rng.choice(["なし", "見積書の写し 1通", "配置図、工程表、作業員名簿"])),
        lambda: pair_row("承認者", person(rng), "承認日", ""),
        lambda: wide_row("備考", ""),
    ]
    for at in sorted(rng.sample(range(len(rows)), rng.randrange(4, 9))):
        rows[at]()
    if not any(m[3] == 3 for m in merges):
        wide_row("備考", rng.choice(SHORT_ITEMS))
    table = _finish(rng, {"kind": "appform", "grid": grid, "merges": merges, "header_rows": 0, "key_cols": None, "aligns": ["l", "l", "l", "l"]}, title=False)
    return table


def crosstab(rng):
    """A cross table with an empty corner, a column of row totals and a
    row of column totals."""
    across = rng.choice([["第1四半期", "第2四半期", "第3四半期", "第4四半期"], ["20代", "30代", "40代", "50代", "60代以上"], ["常勤", "非常勤", "派遣", "委託"], ["月", "火", "水", "木", "金"]])
    down = rng.sample(rng.choice([WARDS, SITES, SUBJECTS, CITIES]), rng.randrange(3, 8))
    corner = rng.choice(["", "", "区分"])
    total = rng.choice(["計", "合計", "Total"])
    values = [[rng.randrange(0, 480) for _ in across] for _ in down]
    grid = [[corner] + across + [total]]
    for name, row in zip(down, values):
        grid.append([name] + [str(v) if v % 11 else "－" for v in row] + [str(sum(v for v in row if v % 11))])
    grid.append([total] + [str(sum(r[c] for r in values if r[c] % 11)) for c in range(len(across))] + [str(sum(v for r in values for v in r if v % 11))])
    return _finish(rng, {"kind": "crosstab", "grid": grid, "header_rows": 1, "key_cols": 1, "aligns": ["l"] + ["r"] * (len(across) + 1)})


def ledger(rng, filler=True):
    """The lines of a bill: goods, quantities and amounts, rows left empty
    under them, and the subtotal, the tax and the total at the foot under
    labels that run over the columns at the left."""
    remark = rng.random() < 0.5
    heads = ["No.", "品名・規格", "数量", "単位", "単価", "金額"] + (["摘要"] if remark else [])
    grid, merges, total = [heads], [], 0
    for n, name in enumerate(rng.sample(GOODS, rng.randrange(3, 9))):
        q, p = rng.randrange(1, 120), rng.randrange(80, 48000)
        total += q * p
        grid.append([str(n + 1), name, str(q), rng.choice(UNITS), f"{p:,}", f"{q * p:,}"] + ([rng.choice(["", "", "軽減税率対象外", "納期2週間", "色：白"])] if remark else []))
    if filler:
        for _ in range(rng.randrange(0, 4)):
            grid.append([""] * len(heads))
    tax = total // 10
    for label, value in ((rng.choice(["小計", "税抜合計"]), total), ("消費税（10%）", tax), (rng.choice(["合計", "税込合計", "ご請求金額"]), total + tax)):
        merges.append([len(grid), 0, 1, 5])
        grid.append([label, "", "", "", "", f"{value:,}"] + ([""] if remark else []))
    table = _finish(rng, {"kind": "ledger", "grid": grid, "merges": merges, "header_rows": 1, "key_cols": 2, "aligns": ["c", "l", "r", "c", "r", "r"] + (["l"] if remark else []), "unjudged": ["row_headers"]}, title=False)
    table["total"] = f"{total + tax:,}"
    return table


BUILDERS = {"sections": sections, "multilevel": multilevel, "rowgroup2": rowgroup2, "multiline": multiline, "numeric": numeric, "wide": wide, "checklist": checklist, "appform": appform, "crosstab": crosstab, "ledger": ledger}

# How a table is ruled: which lines are drawn and how the heading is set.
#   h, v     the lines between rows and between columns: all, none
#   outer    the width of the frame (0: none)
#   inner    the width of the lines inside
#   colour   of the lines; dash: the lines inside are dotted
#   head     fill of the heading rows (None: none); head_text: its colour
#   under    the width of a line under the heading rows (0: as the others)
#   band     fill of every other row (None: none)
RULES = {
    "greygrid": {"h": "all", "v": "all", "outer": 0.5, "inner": 0.5, "colour": "999999", "head": "F2F2F2"},
    "thickbox": {"h": "all", "v": "all", "outer": 1.6, "inner": 0.3, "colour": "000000"},
    "darkhead": {"h": "all", "v": "all", "outer": 0.5, "inner": 0.5, "colour": "7F7F7F", "head": "1F3864", "head_text": "FFFFFF"},
    "thickhead": {"h": "all", "v": "all", "outer": 1.2, "inner": 0.4, "colour": "000000", "under": 1.6},
    "dotted": {"h": "all", "v": "all", "outer": 0.8, "inner": 0.5, "colour": "000000", "dash": True},
    "rowlines": {"h": "all", "v": "none", "outer": 0.8, "inner": 0.4, "colour": "000000"},
    "vbars": {"h": "none", "v": "all", "outer": 0, "inner": 0.4, "colour": "404040", "top_bottom": 0.8},
    "underhead": {"h": "none", "v": "none", "outer": 0, "inner": 0, "colour": "2E75B6", "under": 1.4},
    "bands": {"h": "none", "v": "none", "outer": 0, "inner": 0, "colour": "000000", "head": "BDD7EE", "band": "EAF1FA"},
    "open": {"h": "none", "v": "none", "outer": 0, "inner": 0, "colour": "000000"},
}
LINED = ["greygrid", "thickbox", "darkhead", "thickhead", "dotted"]
# The rulings each kind of table is drawn with: one whose cells are merged,
# empty or of several lines needs lines to be told at all.
RULES_FOR = {
    "sections": LINED + ["rowlines"],
    "multilevel": LINED,
    "rowgroup2": LINED,
    "multiline": LINED + ["rowlines", "bands"],
    "numeric": LINED + ["rowlines", "underhead", "bands", "open", "vbars"],
    "wide": LINED,
    "checklist": LINED,
    "appform": LINED,
    "crosstab": LINED + ["rowlines", "underhead", "bands", "open", "vbars"],
    "ledger": LINED,
}
