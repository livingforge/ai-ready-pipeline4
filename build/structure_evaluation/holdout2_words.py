"""The words and tables of the second hold-out PDF corpus.

Nothing here is shared with corpus_common.py or holdout_words.py: other
fields of work (food production, farming, lodging and travel, libraries,
sports meetings, research), and tables built other ways: records set across
instead of down, a row of units under the headings, marks that point to
notes under the table, a comparison in signs, a month of a calendar, a
statement whose levels show by indentation, a schedule drawn as bars, a
list wrapped into blocks side by side, a form whose rows part at different
places, a form still to be filled in, a programme whose sessions run over
rooms and hours, and headings written on their side.

A table is the dict corpus_common.py describes, with these besides:

    aligns    for each column: l, r or c
    unit      a line set at the right above it, or None
    below     True where the title stands under the table
    notes     the notes under it (`note` is the first)
    unjudged  measures the record does not settle for this table
    widths    relative widths of the columns, where they matter
    indent    for each row, how far its first cell is set in (stub)
    fills     {(row, column): colour} of cells drawn filled (gantt, calendar)
    turned    True where the headings of the columns are written on their side
    blocks    the column each block of a wrapped list starts at
"""

FARMS = ["山あいファーム", "みずほ農園", "朝霧牧場", "七つ森果樹園", "潮風ハーブ園", "里山きのこ工房", "大地の恵み生産組合", "ひまわり養蜂場", "白樺酪農協同組合", "段々畑の会"]
SHOPS = ["麦の穂ベーカリー", "海鮮食堂うしお", "喫茶こもれび", "炭火焼とり八兵衛", "手打ちそば山桜", "洋菓子店ルミエール", "おむすび処たわら", "カレー工房スパイス日和", "港町バル", "茶房つきあかり"]
INNS = ["湯けむりの宿 松風", "ホテル青海", "民宿しおさい", "高原ロッジ白樺", "旅館たちばな", "ゲストハウス縁側", "森のコテージ楓", "ビジネスホテル駅前館"]
TOWNS = ["小樽", "弘前", "会津若松", "日光", "鎌倉", "松本", "高山", "金沢", "伊勢", "奈良", "倉敷", "尾道", "松山", "別府", "長崎", "石垣"]
FAMILY = ["三浦", "菅原", "久保", "野口", "松井", "千葉", "岩崎", "桜井", "木下", "佐野", "大塚", "新井", "平野", "菊地", "杉山", "増田", "小山", "上野", "原田", "古川", "宮本", "内田", "横山", "柴田"]
NAMES = ["航", "澪", "湊", "芽依", "悠", "紬", "樹", "凛", "颯太", "ひなた", "圭吾", "七海", "律", "栞", "朔", "奏"]
CROPS = ["トマト", "きゅうり", "なす", "ほうれん草", "じゃがいも", "玉ねぎ", "にんじん", "かぼちゃ", "いちご", "ぶどう", "もも", "りんご", "枝豆", "とうもろこし", "さつまいも", "大根", "白菜", "ブロッコリー"]
DISHES = ["季節野菜のポトフ", "鶏の照り焼き", "さばの味噌煮", "きのこの炊き込みご飯", "ほうれん草の胡麻和え", "かぼちゃのスープ", "牛すじ煮込み", "自家製ヨーグルト", "りんごのタルト", "抹茶のロールケーキ", "海老と春野菜の天ぷら", "豆腐ハンバーグ", "鯛のカルパッチョ", "山菜そば", "栗おこわ", "梅しらす丼"]
INGREDIENTS = ["薄力粉", "強力粉", "無塩バター", "グラニュー糖", "卵（Mサイズ）", "牛乳", "生クリーム", "ドライイースト", "食塩", "オリーブ油", "はちみつ", "アーモンドプードル", "ココアパウダー", "バニラエッセンス", "米粉", "くるみ"]
ALLERGENS = ["小麦", "卵", "乳", "そば", "落花生", "えび", "かに", "くるみ"]
ROOMS = ["和室8畳", "和室10畳（露天風呂付）", "洋室ツイン", "洋室ダブル", "和洋室", "コテージ（4名用）", "シングル", "特別室「霞」"]
EVENTS = ["100m走", "走り幅跳び", "4×100mリレー", "砲丸投げ", "1500m走", "走り高跳び", "110mハードル", "やり投げ", "綱引き", "玉入れ", "大縄跳び", "障害物競走"]
TEAMS = ["青葉クラブ", "FC みなと", "北風ランナーズ", "市役所チーム", "商店街連合", "山の手AC", "かもめSC", "OB有志", "西地区子ども会", "消防団第3分団"]
GENRES = ["文学", "歴史", "自然科学", "技術・工学", "芸術", "児童書", "郷土資料", "雑誌", "視聴覚資料", "参考図書", "社会科学", "言語"]
BOOKS = ["星をつなぐ手紙", "雨上がりの図書室", "くじらの見る夢", "はじめての土づくり", "発酵のひみつ", "北国の鉄道史", "方言でたどる町歩き", "顕微鏡の中の宇宙", "こどものための料理帖", "古地図で読む城下町", "やさしい統計入門", "山と渓谷の植物誌"]
SAMPLES = ["試料A-1", "試料A-2", "試料B-1", "試料B-2", "対照群", "標準液", "ブランク", "試料C-1", "試料C-2", "希釈液(1:10)"]
REAGENTS = ["塩化ナトリウム", "エタノール(99.5%)", "リン酸緩衝液", "アガロース", "硫酸銅(II)", "酢酸", "水酸化ナトリウム", "グルコース", "トリス塩酸", "過酸化水素水"]
METHODS = ["吸光度測定", "遠心分離", "滴定", "培養（37℃・24時間）", "電気泳動", "pH測定", "乾燥重量の測定", "顕微鏡観察", "ろ過", "加熱還流"]
VENUES = ["大ホール", "会議室A", "会議室B", "展示室", "中庭テント", "研修室1", "研修室2", "多目的室", "体育館", "屋外ステージ"]
WEEK = ["日", "月", "火", "水", "木", "金", "土"]
PLANS = ["素泊まり", "朝食付き", "1泊2食付き", "連泊割", "早期予約", "記念日プラン", "日帰り入浴", "団体（10名以上）"]
STAFF_ROLES = ["店長", "料理長", "農場長", "司書", "審判長", "記録係", "受付担当", "研究代表者", "広報担当", "会計担当", "衛生管理者", "ボランティアリーダー"]
STORES = ["本店", "駅前店", "港店", "山手店", "空港店", "直売所", "オンライン", "催事"]

TITLES = ["直売所運営の手引き", "厨房衛生管理マニュアル", "収穫祭実施計画書", "宿泊約款（抜粋）", "市民スポーツ大会開催要項", "図書館利用規則", "共同研究実施報告書", "新メニュー開発企画書", "体験農園利用案内", "合宿受入れ業務手順書", "蔵書点検作業要領", "実験室安全の手引き", "Harvest Festival Operations Guide", "Laboratory Notebook Policy"]
HEAD_WORDS = ["趣旨", "開催日時", "会場", "参加資格", "申込方法", "参加費", "競技方法", "表彰", "衛生管理", "仕入れ", "保存温度", "貸出期間", "延滞の取扱い", "予約とキャンセル", "チェックイン", "安全上の注意", "測定手順", "結果の記録", "考察", "今後の課題", "問い合わせ先", "雨天時の対応"]
EN_HEADS = ["Overview", "Eligibility", "Schedule", "Safety", "Materials", "Procedure", "Results", "Discussion", "Fees", "Contact"]

SENTENCES = [
    "収穫した野菜は、当日の午前9時までに選別を終え、品目ごとにコンテナへ詰めて直売所へ搬入する。",
    "値札には、品名、生産者名、内容量および税込価格を、はっきりと読める大きさで記載する。",
    "売れ残った葉物野菜は、閉店の30分前から2割引きとし、翌日への持ち越しは行わない。",
    "調理を始める前には、石けんで30秒以上かけて手を洗い、使い捨ての手袋を着用する。",
    "加熱調理の中心温度は75℃で1分以上とし、測定した値をその都度記録簿に書き入れる。",
    "冷蔵庫の庫内温度は開店前と閉店後の1日2回確認し、10℃を超えていた場合は料理長に報告する。",
    "アレルゲンを含むメニューを提供するときは、注文を受けた係が厨房へ口頭と伝票の両方で伝える。",
    "仕込んだ生地は、ラップで覆って冷蔵庫で一晩（8時間以上）休ませてから成形する。",
    "お客様の宿泊予約は、利用日の3か月前の同日午前10時から、電話または専用サイトで受け付ける。",
    "チェックインは15時から、チェックアウトは翌朝10時までとし、延長は1時間ごとに追加料金をいただく。",
    "利用日の7日前から前日までの取消しには宿泊料金の30%、当日の取消しには全額を申し受ける。",
    "大浴場は15時から24時までと、翌朝5時から9時まで利用でき、清掃の時間帯は入場できない。",
    "参加を希望する団体は、所定の申込書に必要事項を記入し、締切日の17時までに事務局へ提出する。",
    "競技は予選と決勝に分けて行い、予選の記録が上位8位までの選手が決勝へ進む。",
    "雨天の場合は体育館で種目を縮小して行い、中止の判断は当日の午前6時に連絡網で知らせる。",
    "表彰は各種目の3位までとし、団体の総合成績は入賞者の得点を合計して決める。",
    "図書の貸出しは1人10冊まで、期間は2週間とし、予約が入っていなければ1回に限り延長できる。",
    "返却が期限を過ぎたときは、延滞した日数と同じ期間、新たな貸出しを受けられない。",
    "館内の資料を複写するときは、申込書を窓口へ出し、著作権法の認める範囲で行う。",
    "蔵書点検の期間中（毎年2月の第2週）は休館とし、返却ポストだけを利用できる。",
    "試料は採取した日のうちに-20℃で凍結し、分析の直前に室温で30分かけて解凍する。",
    "測定は各試料につき3回繰り返し、その平均と標準偏差を結果の表に記入する。",
    "実験ノートには、日付、目的、用いた試薬のロット番号および観察した事実を、消せない筆記具で書く。",
    "廃液は酸、アルカリ、有機溶媒に分けて専用の容器にため、満量の8割に達したら回収を依頼する。",
    "体験農園の区画は1区画あたり15平方メートルで、利用期間は4月から翌年1月までの10か月間とする。",
    "農具と肥料は管理棟で貸し出し、使ったあとは泥を落として元の場所へ戻す。",
    "The market opens at nine and closes when the last crate is sold, usually before two in the afternoon.",
    "Each stallholder keeps a daily record of sales, which the office collects on the first Monday of the month.",
    "Guests may borrow bicycles from the front desk for up to four hours at no charge.",
    "Samples must be labelled with the date, the initials of the collector and a running number.",
    "Entries received after the deadline are placed on a waiting list in the order of arrival.",
    "Books returned to the drop box after closing time are checked in on the next working day.",
    "新しいメニューは、試作と試食を2回以上重ね、原価率が35%以下であることを確かめてから販売する。",
    "ボランティアの集合は開会の1時間前とし、受付で名札と当日の役割表を受け取る。",
    "駐車場は第1から第3まであり、合わせて180台を収容できるが、大会の当日は公共交通機関の利用を勧める。",
    "忘れ物は受付で3か月間保管し、持ち主が現れないときは規定に従って処分する。",
    "館内での飲食は1階のラウンジに限り、ふた付きの飲み物だけは閲覧席へ持ち込める。",
    "天候により収穫量が計画を2割以上下回る見込みのときは、出荷先へ1週間前までに連絡する。",
]
SHORT_ITEMS = ["手洗いと手指の消毒", "冷蔵庫の温度記録", "つり銭の準備", "のぼりの設置", "駐車場の誘導", "ゼッケンの配布", "記録用紙の回収", "返却本の配架", "予約資料の取り置き", "試薬棚の施錠", "保護めがねの着用", "ごみの分別", "受付名簿の照合", "会場の原状回復", "救護所の設営", "アンケートの集計"]
LONG_ITEMS = [
    "開店前に売り場の床を掃き、陳列台を固く絞ったふきんで拭く",
    "包丁とまな板は、肉用、魚用、野菜用を色で分け、使うたびに洗浄と消毒を行う",
    "客室の清掃では、リネンの交換、浴室の水あかの除去、備品の補充をこの順に行う",
    "スタートの合図に先立ち、審判員はコースの上に障害物がないことを目で確かめる",
    "破損した資料を見つけたら、自分で補修せず、状態を記した付せんを付けて担当へ渡す",
    "試薬を量り取る前に天びんの水平を確かめ、ゼロ点を合わせる",
    "収穫用のはさみは、株から株へ移るたびに消毒液へ浸して病気の広がりを防ぐ",
    "団体の到着が予定より30分以上遅れるときは、夕食の開始時刻を厨房と相談して改める",
    "閉館の15分前に館内放送を行い、閲覧席と書架の間に利用者が残っていないかを見回る",
    "ガスの元栓と換気扇の停止を二人で確かめ、点検表に時刻と氏名を記入する",
]
TERMS = [("中心温度", "食品のもっとも熱が伝わりにくい部分の温度をいう。"), ("区画", "体験農園において利用者一組に割り当てる畑の一まとまりをいう。"), ("延滞", "貸出しを受けた資料を返却期限までに返さないことをいう。"), ("予選", "決勝へ進む選手を決めるために行う競技をいう。"), ("対照群", "処理を加えずに同じ条件で測定する試料の集まりをいう。"), ("素泊まり", "食事を付けずに宿泊だけを提供する形態をいう。")]
NOTES = ["※価格はすべて税込みです。", "注）雨天の場合は内容を変更することがあります。", "＊は数量限定の品目を示す。", "※2026年4月1日現在の内容です。", "（注）空欄は取扱いのないことを表す。", "※記号の意味：◎最適　○適　△条件付き　×不可"]
TABLE_TITLES = ["出荷計画", "月別の来場者数", "客室料金表", "種目別エントリー数", "新着図書一覧", "測定結果", "仕入れ先一覧", "当番表", "原材料の配合", "貸出統計", "作付け計画", "収支のまとめ"]
WATERMARKS = ["見本", "SAMPLE", "未定稿", "回収", "部外秘"]
BOX_LABELS = ["注意", "警告", "ヒント", "重要", "メモ", "参考"]
CODE_LINES = [
    "date,item,weight_kg,price",
    "2026-05-03,tomato,12.5,4800",
    "2026-05-03,cucumber,8.0,2400",
    "SELECT title, due FROM loans WHERE returned IS NULL;",
    "mean = sum(values) / len(values)",
    "if temperature > 10: notify(chef)",
    "export REPORT_DIR=/var/festival/2026",
    "python tally.py --event relay --heat 2",
    "for row in ledger: total += row.amount",
    "curl -s https://example.jp/api/rooms?date=2026-08-11",
    "# 集計結果は results.csv に書き出す",
    "print(f\"{name}: {score:.2f} 点\")",
]
RUBY = [("収穫", "しゅうかく"), ("搬入", "はんにゅう"), ("延滞", "えんたい"), ("試薬", "しやく"), ("陳列", "ちんれつ"), ("解凍", "かいとう"), ("蔵書", "ぞうしょ"), ("審判", "しんぱん"), ("複写", "ふくしゃ"), ("消毒", "しょうどく"), ("宿泊", "しゅくはく"), ("生地", "きじ"), ("廃液", "はいえき"), ("肥料", "ひりょう"), ("閲覧", "えつらん"), ("料金", "りょうきん")]
FOREIGN = [
    "本手册介绍了市场的开放时间和摊位的申请方法。",
    "住宿的客人可以在前台免费借用自行车。",
    "시장은 오전 9시에 문을 열고 오후 2시쯤 닫습니다.",
    "도서는 한 사람당 열 권까지 2주 동안 빌릴 수 있습니다.",
    "Η αγορά ανοίγει στις εννέα το πρωί.",
    "Библиотека закрыта во вторую неделю февраля.",
    "Le marché ouvre à neuf heures et ferme vers quatorze heures.",
    "Die Proben werden bei −20 °C gelagert und vor der Messung aufgetaut.",
    "ＡＢＣ農園の直売所は、毎週土曜日の９：００～１４：００に営業しています。",
    "ﾊｰﾌﾞﾃｨｰ（ｶﾓﾐｰﾙ）は１杯４５０円、ｾｯﾄで６８０円です。",
]


def person(rng):
    return f"{rng.choice(FAMILY)} {rng.choice(NAMES)}"


def day(rng):
    return f"{rng.randrange(2025, 2028)}年{rng.randrange(1, 13)}月{rng.randrange(1, 29)}日"


def yen(rng, low=120, high=98000, step=10):
    return f"{rng.randrange(low, high, step):,}"


# ---------------------------------------------------------------------------
# Tables
# ---------------------------------------------------------------------------


def _finish(rng, table, title=True, note=True):
    table.setdefault("merges", [])
    table.setdefault("unit", None)
    table.setdefault("unjudged", [])
    table.setdefault("notes", [])
    table["title"] = rng.choice(TABLE_TITLES) if title and rng.random() < 0.8 else None
    if note and not table["notes"] and rng.random() < 0.35:
        table["notes"] = [rng.choice(NOTES[:5])]
    table["note"] = table["notes"][0] if table["notes"] else None
    table["below"] = bool(table["title"]) and rng.random() < 0.3
    table["merges"] = sorted(table["merges"])
    return table


def transposed(rng):
    """Records set across: every row is one property, every column one record."""
    kind = rng.choice(["room", "crop", "book"])
    count = rng.randrange(2, 6)
    if kind == "room":
        rows = [["客室"] + rng.sample(ROOMS, count), ["定員"] + [f"{rng.randrange(1, 7)}名" for _ in range(count)], ["広さ"] + [f"{rng.randrange(12, 60)}㎡" for _ in range(count)], ["1泊料金"] + [f"{yen(rng, 6000, 42000, 500)}円" for _ in range(count)], ["食事"] + [rng.choice(["朝夕付き", "朝食のみ", "なし"]) for _ in range(count)], ["禁煙"] + [rng.choice(["○", "×"]) for _ in range(count)], ["眺望"] + [rng.choice(["海側", "山側", "庭園", "市街"]) for _ in range(count)]]
    elif kind == "crop":
        rows = [["品目"] + rng.sample(CROPS, count), ["種まき"] + [f"{rng.randrange(2, 10)}月{rng.choice(['上旬', '中旬', '下旬'])}" for _ in range(count)], ["収穫"] + [f"{rng.randrange(5, 13)}月{rng.choice(['上旬', '中旬', '下旬'])}" for _ in range(count)], ["株間"] + [f"{rng.randrange(15, 90, 5)}cm" for _ in range(count)], ["追肥"] + [f"{rng.randrange(1, 4)}回" for _ in range(count)], ["難しさ"] + [rng.choice(["やさしい", "ふつう", "むずかしい"]) for _ in range(count)]]
    else:
        rows = [["書名"] + rng.sample(BOOKS, count), ["著者"] + [person(rng) for _ in range(count)], ["分類"] + [rng.choice(GENRES) for _ in range(count)], ["出版年"] + [f"{rng.randrange(1988, 2027)}年" for _ in range(count)], ["所蔵"] + [f"{rng.randrange(1, 6)}冊" for _ in range(count)], ["貸出"] + [rng.choice(["可", "館内のみ", "予約中"]) for _ in range(count)]]
    rows = rows[: rng.randrange(4, len(rows) + 1)]
    return _finish(rng, {"kind": "transposed", "grid": rows, "header_rows": 0, "key_cols": 1, "aligns": ["l"] + ["c"] * count, "unjudged": ["column_headers", "row_headers", "header_links"]})


def units(rng):
    """A row of units under the headings of the columns."""
    lead = rng.choice([("品目", CROPS), ("料理", DISHES), ("店舗", STORES), ("試料", SAMPLES)])
    measures = rng.sample([("出荷量", "(kg)", 5, 900, 0), ("単価", "(円/kg)", 80, 2400, 0), ("売上", "(千円)", 12, 9800, 0), ("前年比", "(%)", 70, 140, 1), ("来客数", "(人)", 30, 4200, 0), ("廃棄率", "(%)", 0, 12, 1), ("重量", "(g)", 10, 800, 1), ("濃度", "(mg/L)", 1, 250, 2), ("原価", "(円)", 40, 1800, 0), ("作付面積", "(a)", 2, 120, 1), ("糖度", "(°Bx)", 6, 18, 1)], rng.randrange(3, 6))
    names = rng.sample(lead[1], rng.randrange(4, min(10, len(lead[1])) + 1))
    top = [lead[0]] + [m[0] for m in measures]
    second = [""] + [m[1] for m in measures]
    grid = [top, second]
    for name in names:
        grid.append([name] + [f"{rng.uniform(lo, hi):,.{dec}f}" for _, _, lo, hi, dec in measures])
    return _finish(rng, {"kind": "units", "grid": grid, "merges": [[0, 0, 2, 1]], "header_rows": 2, "key_cols": 1, "aligns": ["l"] + ["r"] * len(measures)})


def footnoted(rng):
    """Marks in the cells that point to the notes under the table."""
    style = rng.choice(["*{n}", "※{n}", "{n})", "（注{n}）"])
    heads = ["プラン", "平日", "休前日", "特定日", "備考"]
    grid = [heads]
    plans = rng.sample(PLANS, rng.randrange(3, 7))
    for plan in plans:
        grid.append([plan] + [yen(rng, 4000, 38000, 100) for _ in range(3)] + [rng.choice(["", "", "要予約", "2名様より", "現金のみ"])])
    reasons = ["特定日は8月11日から16日まで、および12月29日から1月3日までをいう。", "小学生は大人料金の70%、未就学のお子様は無料とする。", "入湯税（1人150円）を別に申し受ける。", "3連泊以上で2泊目以降を10%割り引く。", "料金は1室2名で利用したときの1名分を示す。"]
    count = rng.randrange(2, 4)
    notes = []
    places = [(0, 3)] + rng.sample([(r, c) for r in range(1, len(grid)) for c in range(0, 4)], count - 1)
    for n, (r, c) in enumerate(places, 1):
        mark = style.format(n=n)
        grid[r][c] += mark
        notes.append(f"{mark} {reasons[n - 1]}")
    cut = rng.choice([4, 5])
    grid = [row[:cut] for row in grid]
    return _finish(rng, {"kind": "footnoted", "grid": grid, "header_rows": 1, "key_cols": 1, "aligns": ["l", "r", "r", "r", "l"][:cut], "notes": notes, "unit": rng.choice([None, "（単位：円）", "（1名あたり・税込）"])}, note=False)


def compare(rng):
    """A comparison in signs."""
    lead, pool = rng.choice([("品種", CROPS), ("会場", VENUES), ("宿", INNS)])
    criteria = rng.sample(["育てやすさ", "収量", "病気への強さ", "保存性", "味", "価格", "広さ", "駅からの近さ", "駐車場", "音響", "バリアフリー", "眺め", "食事", "Wi-Fi"], rng.randrange(3, 7))
    signs = rng.choice([["◎", "○", "△", "×"], ["○", "△", "×", "－"], ["A", "B", "C"], ["★★★", "★★", "★"]])
    names = rng.sample(pool, rng.randrange(3, min(8, len(pool)) + 1))
    grid = [[lead] + criteria] + [[name] + [rng.choice(signs) for _ in criteria] for name in names]
    table = {"kind": "compare", "grid": grid, "header_rows": 1, "key_cols": 1, "aligns": ["l"] + ["c"] * len(criteria)}
    if signs[0] == "◎" and rng.random() < 0.6:
        table["notes"] = [NOTES[5]]
    return _finish(rng, table, note=False)


def calendar(rng):
    """A month: seven days across, a week in each row."""
    first, days = rng.randrange(7), rng.choice([28, 30, 31])
    events = rng.sample(["朝市", "定休日", "収穫祭", "予選", "決勝", "休館日", "おはなし会", "棚卸し", "満室", "料理教室", "団体予約", "田植え体験", "蔵書点検", "安全講習"], rng.randrange(3, 8))
    marked = dict(zip(rng.sample(range(1, days + 1), len(events)), events))
    grid, row = [list(WEEK)], [""] * first
    fills = {}
    for n in range(1, days + 1):
        if len(row) == 7:
            grid.append(row)
            row = []
        row.append(f"{n}\n{marked[n]}" if n in marked else str(n))
        if n in marked and rng.random() < 0.5:
            fills[len(grid), len(row) - 1] = "tint"
    grid.append(row + [""] * (7 - len(row)))
    table = _finish(rng, {"kind": "calendar", "grid": grid, "header_rows": 1, "key_cols": None, "aligns": ["l"] * 7, "fills": fills, "widths": [1] * 7}, title=False, note=False)
    table["title"] = f"{rng.randrange(2026, 2028)}年{rng.randrange(1, 13)}月の予定" if rng.random() < 0.8 else None
    table["below"] = False
    return table


def stub(rng):
    """A statement whose levels show by how far the first cell is set in."""
    periods = rng.choice([["当年度", "前年度"], ["予算", "決算", "差異"], ["4月", "5月", "6月"]])
    plan = rng.choice([
        [("収入の部", ["売上（直売所）", "売上（卸）", "体験料", "補助金"]), ("支出の部", ["種苗費", "肥料費", "人件費", "光熱費", "修繕費"])],
        [("営業収益", ["宿泊料", "料飲収入", "売店収入"]), ("営業費用", ["食材費", "リネン費", "水道光熱費", "広告費"]), ("営業外", ["受取利息", "雑収入"])],
        [("大会収入", ["参加料", "協賛金", "物品販売"]), ("大会支出", ["会場費", "賞品費", "印刷費", "保険料", "謝礼"])],
    ])
    grid, indent = [["科目"] + periods], [0]
    for section, items in plan:
        grid.append([section] + [""] * len(periods))
        indent.append(0)
        sums = [0] * len(periods)
        for item in rng.sample(items, rng.randrange(2, len(items) + 1)):
            values = [rng.randrange(20, 9600) for _ in periods]
            sums = [a + b for a, b in zip(sums, values)]
            grid.append([item] + [f"{v:,}" for v in values])
            indent.append(1)
        grid.append([section[:-2] + "合計" if section.endswith("の部") else section + " 計"] + [f"{v:,}" for v in sums])
        indent.append(0)
    return _finish(rng, {"kind": "stub", "grid": grid, "header_rows": 1, "key_cols": 1, "aligns": ["l"] + ["r"] * len(periods), "indent": indent, "unit": rng.choice(["（単位：千円）", "（千円）", None])})


def gantt(rng):
    """A schedule drawn as bars: the cells of the months a task runs in are
    filled and hold no text."""
    across = rng.choice([["4月", "5月", "6月", "7月", "8月", "9月"], ["1週", "2週", "3週", "4週", "5週", "6週", "7週", "8週"], ["春", "夏", "秋", "冬"], [f"{n}月" for n in range(1, 13)]])
    tasks = rng.sample(["土づくり", "種まき", "育苗", "定植", "追肥", "収穫", "出荷", "会場予約", "参加者募集", "プログラム作成", "備品の手配", "リハーサル", "本番", "報告書作成", "試料採取", "分析", "論文執筆"], rng.randrange(4, 9))
    grid, fills = [["作業"] + across], {}
    for r, task in enumerate(tasks, 1):
        start = rng.randrange(len(across) - 1)
        end = rng.randrange(start, min(len(across), start + max(2, len(across) // 2)))
        for c in range(start, end + 1):
            fills[r, c + 1] = "bar"
        grid.append([task] + [""] * len(across))
    with_owner = rng.random() < 0.4
    if with_owner:
        grid[0].append("担当")
        for row in grid[1:]:
            row.append(person(rng).split()[0])
    return _finish(rng, {"kind": "gantt", "grid": grid, "header_rows": 1, "key_cols": 1, "aligns": ["l"] + ["c"] * len(across) + (["l"] if with_owner else []), "fills": fills, "widths": [4] + [1] * len(across) + ([2] if with_owner else []), "unjudged": ["header_links"]})


def wrapped(rng):
    """A long narrow list wrapped into blocks side by side, the headings
    written again at the top of each block."""
    heads, make = rng.choice([
        (["番号", "氏名"], lambda n: [str(n + 1), person(rng)]),
        (["品名", "価格"], lambda n: [rng.choice(DISHES + CROPS), yen(rng, 100, 3000)]),
        (["ゼッケン", "所属", "記録"], lambda n: [str(100 + n * 3 + rng.randrange(3)), rng.choice(TEAMS), f"{rng.randrange(11, 15)}.{rng.randrange(10, 99)}"]),
        (["請求記号", "書名"], lambda n: [f"{rng.randrange(0, 999):03}.{rng.randrange(1, 9)}", rng.choice(BOOKS)]),
    ])
    blocks = 2 if len(heads) == 3 else rng.choice([2, 3])
    per = rng.randrange(4, 11)
    total = per * blocks - rng.randrange(0, min(per - 1, 4))
    records = [make(n) for n in range(total)]
    grid = [heads * blocks]
    for r in range(per):
        row = []
        for b in range(blocks):
            n = b * per + r
            row += records[n] if n < total else [""] * len(heads)
        grid.append(row)
    aligns = (["l"] * len(heads)) * blocks
    return _finish(rng, {"kind": "wrapped", "grid": grid, "header_rows": 1, "key_cols": None, "aligns": aligns, "blocks": [b * len(heads) for b in range(blocks)], "unjudged": ["row_headers", "header_links"]})


def _units_table(rows, total):
    """The grid and merges of rows given as [(text, units), ...] that part
    the same `total` at places of their own. A cell may be (text, units,
    rows) to run down over rows; the rows under it leave its units out with
    (None, units)."""
    cuts = {0, total}
    for row in rows:
        at = 0
        for cell in row:
            at += cell[1]
            cuts.add(at)
    cuts = sorted(cuts)
    column = {cut: n for n, cut in enumerate(cuts)}
    grid = [[""] * (len(cuts) - 1) for _ in rows]
    merges = []
    for r, row in enumerate(rows):
        at = 0
        for cell in row:
            text, size = cell[0], cell[1]
            c0, c1 = column[at], column[at + size]
            at += size
            if text is None:
                continue
            down = cell[2] if len(cell) > 2 else 1
            grid[r][c0] = text
            if c1 - c0 > 1 or down > 1:
                merges.append([r, c0, down, c1 - c0])
        assert at == total, (r, row)
    widths = [b - a for a, b in zip(cuts, cuts[1:])]
    return grid, merges, widths


def irregular(rng):
    """A filled-in form whose rows part at places of their own."""
    form = rng.choice(["entry", "stay", "loan"])
    p, d = person(rng), day(rng)
    if form == "entry":
        rows = [
            [("大会名", 3), (rng.choice(["第12回 市民陸上競技大会", "春季スポーツフェスティバル", "地区対抗運動会"]), 9)],
            [("団体名", 3), (rng.choice(TEAMS), 5), ("区分", 2), (rng.choice(["一般", "高校", "中学", "小学"]), 2)],
            [("代表者", 3), (p, 3), ("電話", 2), (f"0{rng.randrange(10, 99)}-{rng.randrange(100, 999)}-{rng.randrange(1000, 9999)}", 4)],
            [("種目", 4), ("選手氏名", 4), ("年齢", 2), ("最高記録", 2)],
        ] + [[(rng.choice(EVENTS), 4), (person(rng), 4), (str(rng.randrange(12, 68)), 2), (f"{rng.randrange(10, 59)}.{rng.randrange(10, 99)}", 2)] for _ in range(rng.randrange(2, 5))] + [
            [("参加料", 3), (f"{yen(rng, 500, 6000, 500)}円", 3), ("納入日", 3), (d, 3)],
        ]
    elif form == "stay":
        rows = [
            [("宿泊者名", 2), (p, 4), ("人数", 2), (f"大人{rng.randrange(1, 5)}名 子ども{rng.randrange(0, 4)}名", 4)],
            [("到着日", 2), (d, 2), ("泊数", 2), (f"{rng.randrange(1, 5)}泊", 2), ("客室", 2), (rng.choice(ROOMS), 2)],
            [("ご住所", 2), (f"{rng.choice(TOWNS)}市{rng.choice(['本町', '緑町', '東', '港'])}{rng.randrange(1, 6)}丁目{rng.randrange(1, 30)}番{rng.randrange(1, 20)}号", 10)],
            [("夕食", 2), (rng.choice(["18:00", "18:30", "19:00", "なし"]), 2), ("朝食", 2), (rng.choice(["7:00", "7:30", "8:00"]), 2), ("送迎", 2), (rng.choice(["要", "不要"]), 2)],
            [("ご要望", 2), (rng.choice(["食物アレルギー（えび・かに）あり", "記念日のためケーキを希望", "車いすを利用", "特になし"]), 10)],
        ]
    else:
        rows = [
            [("利用者番号", 3), (f"{rng.randrange(10000, 99999)}", 3), ("申込日", 2), (d, 4)],
            [("氏名", 3), (p, 5), ("連絡先", 2), (f"内線 {rng.randrange(100, 999)}", 2)],
            [("資料名", 6), ("請求記号", 3), ("返却期限", 3)],
        ] + [[(rng.choice(BOOKS), 6), (f"{rng.randrange(0, 999):03}.{rng.randrange(1, 9)}", 3), (day(rng), 3)] for _ in range(rng.randrange(2, 5))] + [
            [("受付", 2), (person(rng).split()[0], 2), ("確認", 2), (person(rng).split()[0], 2), ("備考", 2), (rng.choice(["", "相互貸借", "延長1回"]), 2)],
        ]
    grid, merges, widths = _units_table(rows, 12)
    return _finish(rng, {"kind": "irregular", "grid": grid, "merges": merges, "header_rows": 0, "key_cols": None, "aligns": ["l"] * len(grid[0]), "widths": widths, "unjudged": ["column_headers", "row_headers", "header_links"]}, title=False, note=False)


def blankform(rng):
    """A form still to be filled in: names of fields beside empty cells."""
    form = rng.choice(["apply", "report", "order"])
    if form == "apply":
        rows = [
            [("ふりがな", 2), ("", 6), ("性別", 1), ("", 3)],
            [("氏名", 2), ("", 6), ("年齢", 1), ("歳", 3)],
            [("住所", 2), ("〒", 10)],
            [("電話番号", 2), ("", 4), ("緊急連絡先", 2), ("", 4)],
            [("希望日", 2), ("　　年　　月　　日", 4), ("人数", 2), ("名", 4)],
            [("希望コース", 2), ("□ 午前　□ 午後　□ 終日", 10)],
            [("備考", 2), ("", 10)],
        ]
    elif form == "report":
        rows = [
            [("実施日", 2), ("　　年　　月　　日（　）", 5), ("天候", 2), ("", 3)],
            [("担当者", 2), ("", 5), ("確認者", 2), ("", 3)],
            [("項目", 4), ("結果", 2), ("気づいたこと", 6)],
        ] + [[(item, 4), ("良・否", 2), ("", 6)] for item in rng.sample(SHORT_ITEMS, rng.randrange(3, 6))] + [
            [("特記事項", 2), ("", 10)],
        ]
    else:
        rows = [
            [("注文日", 2), ("", 4), ("納品希望日", 3), ("", 3)],
            [("お届け先", 2), ("", 10)],
            [("品名", 5), ("数量", 2), ("単価", 2), ("金額", 3)],
        ] + [[("", 5), ("", 2), ("", 2), ("", 3)] for _ in range(rng.randrange(3, 6))] + [
            [("合計", 9), ("", 3)],
        ]
    grid, merges, widths = _units_table(rows, 12)
    return _finish(rng, {"kind": "blankform", "grid": grid, "merges": merges, "header_rows": 0, "key_cols": None, "aligns": ["l"] * len(grid[0]), "widths": widths, "unjudged": ["column_headers", "row_headers", "header_links"]}, title=False, note=False)


def timetable(rng):
    """A programme: hours down, rooms across; a session may run over all
    the rooms, or on into the next hour."""
    rooms = rng.sample(VENUES, rng.randrange(2, 5))
    hour, minute = rng.choice([(9, 0), (9, 30), (10, 0), (13, 0)])
    talks = ["開会のあいさつ", "基調講演", "土づくり講座", "発酵食品の科学", "郷土料理の実演", "読み聞かせの会", "審判講習", "測定の基礎", "昼休み", "意見交換会", "ポスター発表", "閉会式", "収穫体験", "調理実習", "記録の付け方", "安全講習", "交流試合", "書庫見学"]
    rng.shuffle(talks)
    slots = rng.randrange(4, 8)
    grid, merges = [["時間"] + rooms], []
    taken = set()
    for r in range(1, slots + 1):
        end_minute = minute + rng.choice([45, 60, 90])
        label = f"{hour}:{minute:02}～{hour + end_minute // 60}:{end_minute % 60:02}"
        hour, minute = hour + end_minute // 60, end_minute % 60
        row = [label] + [""] * len(rooms)
        whole = (r in (1, slots) or rng.random() < 0.15) and not any((r, c) in taken for c in range(1, len(rooms) + 1))
        if whole and len(rooms) > 1:
            row[1] = talks.pop()
            merges.append([r, 1, 1, len(rooms)])
        else:
            for c in range(1, len(rooms) + 1):
                if (r, c) in taken:
                    continue
                if rng.random() < 0.15:
                    continue
                row[c] = talks.pop() if talks else "（予備）"
                if r < slots - 1 and rng.random() < 0.18:
                    merges.append([r, c, 2, 1])
                    taken.add((r + 1, c))
        grid.append(row)
    return _finish(rng, {"kind": "timetable", "grid": grid, "merges": merges, "header_rows": 1, "key_cols": 1, "aligns": ["c"] * (len(rooms) + 1), "widths": [2] + [3] * len(rooms), "unjudged": ["header_links"]})


def turned(rng):
    """Headings of the columns written on their side over narrow columns."""
    lead, pool = rng.choice([("氏名", None), ("料理", DISHES), ("班", ["A班", "B班", "C班", "D班", "E班", "F班", "G班"])])
    across = rng.sample(ALLERGENS if lead == "料理" else SHORT_ITEMS[:10], rng.randrange(4, 8))
    names = [person(rng) for _ in range(rng.randrange(4, 9))] if pool is None else rng.sample(pool, rng.randrange(4, min(8, len(pool)) + 1))
    sign = rng.choice([["○", ""], ["●", "", ""], ["✓", ""], ["済", "未"]])
    grid = [[lead] + across] + [[name] + [rng.choice(sign) for _ in across] for name in names]
    return _finish(rng, {"kind": "turned", "grid": grid, "header_rows": 1, "key_cols": 1, "aligns": ["l"] + ["c"] * len(across), "turned": True, "widths": [5] + [1] * len(across)})


def actions(rng):
    """What a meeting left to do: who, by when."""
    grid = [["No.", "内容", "担当", "期限"]]
    for n, item in enumerate(rng.sample(SHORT_ITEMS + LONG_ITEMS[:4], rng.randrange(3, 6)), 1):
        grid.append([str(n), item, person(rng).split()[0], f"{rng.randrange(1, 13)}/{rng.randrange(1, 29)}"])
    table = _finish(rng, {"kind": "actions", "grid": grid, "header_rows": 1, "key_cols": 2, "aligns": ["c", "l", "l", "c"], "widths": [1, 7, 2, 2]}, title=False, note=False)
    return table


BUILDERS = {"transposed": transposed, "units": units, "footnoted": footnoted, "compare": compare, "calendar": calendar, "stub": stub, "gantt": gantt, "wrapped": wrapped, "irregular": irregular, "blankform": blankform, "timetable": timetable, "turned": turned}

# How a table is ruled.
#   grid       a black line about every cell
#   double     a double line about the table and under the headings, hair lines within
#   gaps       no line: filled cells, a white gap between them
#   outer      a frame about the table and filled headings, nothing within
#   rowdots    a line over and under the table, dotted lines between the rows
#   colbands   no line: every other column tinted
#   headfill   no line: the row of headings filled
#   underlines a line under each cell that stops short of the next cell
LINED = ["grid", "double", "gaps"]
RULES_FOR = {
    "transposed": ["grid", "double", "gaps", "outer", "rowdots", "headfill"],
    "units": ["grid", "double", "gaps", "outer", "rowdots", "colbands", "headfill", "underlines"],
    "footnoted": ["grid", "double", "gaps", "outer", "rowdots", "colbands", "headfill", "underlines"],
    "compare": ["grid", "double", "gaps", "outer", "rowdots", "colbands", "headfill", "underlines"],
    "calendar": LINED,
    "stub": ["rowdots", "headfill", "outer", "underlines", "double", "grid"],
    "gantt": LINED,
    "wrapped": ["grid", "double", "gaps", "rowdots", "headfill"],
    "irregular": LINED,
    "blankform": ["grid", "double"],
    "timetable": LINED,
    "turned": ["grid", "double", "gaps"],
    "actions": ["grid", "double", "gaps", "outer", "rowdots", "headfill", "underlines"],
}
