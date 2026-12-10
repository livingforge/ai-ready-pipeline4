"""The words of the hold-out picture corpus: other trades than those of
corpus_common.py (a hospital, a school, housing, staff, haulage, plant, and
English of the web), longer and more varied, with units, negative numbers
and dates of the era."""

NAMES = ["大久保 千尋", "長谷川 蓮", "小野寺 楓", "五十嵐 悠真", "宇佐美 琴音", "久保田 陽向", "安藤 紗希", "松尾 颯太", "野口 莉子", "桑原 一輝", "西村 美月", "服部 大和", "Emily Carter", "Liam O'Brien", "Sofia Marino"]
FIRMS = ["みらい総合病院", "北浜メディカルセンター", "つばさ学園高等学校", "緑ヶ丘不動産販売", "千代田ロジスティクス", "東雲プラント工業", "かもめ薬局", "桐生エンジニアリング", "Northwind Traders", "Contoso Health", "白樺ホームズ", "荒川精機"]
CLINICS = ["内科", "外科", "小児科", "眼科", "整形外科", "皮膚科", "耳鼻咽喉科", "産婦人科", "循環器内科", "脳神経外科", "泌尿器科", "リハビリテーション科"]
WARDS = ["東3病棟", "西5病棟", "南2病棟", "ICU", "救急外来", "北4病棟", "緩和ケア病棟"]
SUBJECTS = ["現代文", "数学Ⅱ", "英語表現", "物理基礎", "世界史B", "化学", "情報Ⅰ", "保健体育", "地理総合", "古典"]
CLASSES = ["1年A組", "1年B組", "2年A組", "2年C組", "3年B組", "3年D組"]
HOUSES = ["グランメゾン青葉台", "サンハイツ桜木", "パークサイド緑町", "レジデンス北山", "コーポ松風", "リバーテラス千歳", "メゾン・ド・楓", "シティタワー中央"]
STATIONS = ["桜木町駅 徒歩5分", "青葉台駅 徒歩12分", "北山駅 バス8分", "千歳船橋駅 徒歩3分", "緑町駅 徒歩9分", "中央公園前 徒歩1分"]
LAYOUTS = ["1LDK", "2DK", "3LDK", "ワンルーム", "2LDK+S", "4LDK"]
GRADES = ["主任", "係長", "課長代理", "一般職", "専門職", "嘱託"]
LEAVE = ["年次有給", "育児休業", "介護休暇", "振替休日", "特別休暇", "時間単位年休"]
HUBS = ["厚木ゲートウェイ", "関西中継センター", "苫小牧デポ", "福岡南営業所", "仙台港ターミナル", "名古屋西ハブ", "新潟東倉庫"]
PARCEL = ["配達完了", "輸送中", "持戻り", "保管中", "集荷済み", "通関待ち"]
PLANT = ["第2ボイラー", "冷却塔ポンプB", "空気圧縮機 No.3", "搬送コンベヤ L4", "排水処理槽", "変圧器 TR-1", "集塵機", "射出成形機 7号"]
VERDICT = ["良", "要観察", "要修理", "良", "使用停止"]
HOSTS = ["web-prod-01", "api-gw-eu-2", "db-replica-3", "cache-ap-01", "batch-worker-7", "auth-us-east", "search-idx-4", "mq-broker-2"]
REGIONS_EN = ["us-east-1", "eu-west-2", "ap-northeast-1", "sa-east-1", "ap-south-1"]
STATE_EN = ["Healthy", "Degraded", "Restarting", "Draining", "Unreachable"]
CHANGES = ["Fixed a crash when the session token expired", "Added CSV export to the audit log page", "Improved cold-start latency by caching the schema", "Deprecated the v1 webhook endpoint", "Updated the TLS configuration to disable weak ciphers", "Resolved a race in the job scheduler"]
MEDS = ["アムロジピン錠 5mg", "ロキソプロフェン錠 60mg", "メトホルミン錠 250mg", "ランソプラゾールOD錠 15mg", "クラリスロマイシン錠 200mg", "酸化マグネシウム錠 330mg"]
DOSE = ["1日1回 朝食後", "1日3回 毎食後", "1日2回 朝夕食後", "就寝前", "疼痛時 頓用"]
ACCOUNTS = ["売上高", "売上原価", "販売費及び一般管理費", "営業利益", "営業外収益", "経常利益", "法人税等", "当期純利益"]

JP = [
    "外来の受付は午前8時30分に始まり、初診の方は紹介状と保険証をご持参ください。",
    "検査結果は通常3営業日以内に主治医から説明し、希望があれば写しをお渡しします。",
    "面会時間は平日14時から19時までとし、感染症の流行期には制限する場合があります。",
    "夜間の急患は救急外来の窓口で受け付け、重症度に応じて診察の順番が前後します。",
    "期末考査の範囲は教科書の第4章から第7章までで、提出物の締切は試験当日の朝です。",
    "欠席の連絡は当日の午前8時までに保護者から担任へ電話または連絡帳で行ってください。",
    "修学旅行の班別行動では、必ず3人以上で移動し、17時までに宿舎へ戻ること。",
    "部活動は原則として18時30分までとし、延長するときは顧問の許可を得る。",
    "賃料は毎月27日までに翌月分を指定の口座へ振り込むものとし、振込手数料は借主の負担とします。",
    "退去の申し出は解約日の1か月前までに書面で行い、立会いの日程を管理会社と調整します。",
    "専有面積は壁芯で測った値であり、登記簿上の面積とは異なることがあります。",
    "ペットの飼育は小型犬または猫1匹までとし、敷金を1か月分追加でお預かりします。",
    "時間外勤務は事前に上長の承認を受け、月45時間を超える見込みのときは人事部へ届け出る。",
    "年次有給休暇は入社から6か月後に10日を付与し、以後1年ごとに日数を加算する。",
    "在宅勤務の日は始業時と終業時に勤怠システムへ打刻し、業務内容を日報に記載する。",
    "評価面談は半期に1回行い、目標の達成度と行動の両面から5段階で判定する。",
    "集荷の締切は平日17時で、それ以降の依頼は翌営業日の扱いになります。",
    "冷蔵品は摂氏2度から8度の範囲を保って輸送し、温度記録を荷受人へ提出します。",
    "不在のときは不在票を投函し、7日間営業所で保管した後に差出人へ返送します。",
    "重量が30kgを超える荷物は2名で配達するため、追加料金がかかります。",
    "ボイラーの圧力が0.8MPaを超えたときは安全弁が作動し、警報が中央監視室に表示される。",
    "月例点検では軸受の温度、振動値、潤滑油の量を記録し、基準を外れた項目に印を付ける。",
    "作業の前には必ず電源を遮断し、施錠と表示札によって再投入を防ぐこと。",
    "フィルターの差圧が250Paに達したら交換時期とみなし、予備品の在庫を確認する。",
    "令和8年4月1日以降に申し込まれた契約から、新しい料金表を適用します。",
    "前年同期と比べて来院者数は3.2%減少したが、1人あたりの診療単価は上昇した。",
    "アンケートの回収率は68.4%で、設問12の自由記述には214件の意見が寄せられた。",
    "津波警報が発表されたときは、掲示された経路に従って高台の避難場所へ移動する。",
]
EN = [
    "The deployment pipeline promotes a build only after every integration test has passed.",
    "Each request carries a trace identifier so that a slow call can be followed across services.",
    "Tokens expire after fifteen minutes; the client refreshes them silently in the background.",
    "Rolling back takes under two minutes because the previous image stays warm on every node.",
    "Uploads larger than 25 MB are split into chunks and reassembled on the storage tier.",
    "The dashboard refreshes every thirty seconds and highlights hosts that miss a heartbeat.",
    "Passwords are hashed with a per-user salt and are never written to the application log.",
    "A feature flag lets the team enable the new checkout for 5% of visitors at first.",
    "Queries that scan more than a million rows are rejected unless a date range is given.",
    "Backups are encrypted at rest and restored once a quarter to prove that they work.",
]
TITLES = ["外来診療のご案内", "入院のしおり", "学年通信 第14号", "定期考査のお知らせ", "重要事項説明書（抜粋）", "入居のてびき", "就業規則の改定について", "勤怠システム利用ガイド", "配送サービス約款", "設備保全マニュアル", "Release notes", "Getting started", "Incident report", "防災訓練の実施について"]
HEADS = ["ご利用にあたって", "受付時間", "注意事項", "お問い合わせ先", "提出書類", "料金について", "変更点", "対象となる方", "手続きの流れ", "よくある質問", "Overview", "Known issues", "Next steps", "Requirements"]
NOTES = ["※税込価格です。", "※令和8年3月末時点の実績です。", "注）▲は前年比の減少を示す。", "※空欄は未実施。", "* Times are shown in UTC.", "※面積は壁芯による。", "注）欠席は出席停止を含まない。", "※数値は速報値であり、後日訂正することがある。"]

CODE = [
    ["def retry(fn, attempts=3, delay=0.5):", "    for n in range(attempts):", "        try:", "            return fn()", "        except TimeoutError:", "            time.sleep(delay * 2 ** n)", "    raise RuntimeError('gave up')"],
    ["SELECT ward, COUNT(*) AS beds", "FROM admissions", "WHERE discharged_at IS NULL", "GROUP BY ward", "HAVING COUNT(*) > 20", "ORDER BY beds DESC;"],
    ["const res = await fetch(`/api/v2/orders/${id}`);", "if (!res.ok) {", "  throw new Error(`HTTP ${res.status}`);", "}", "const order = await res.json();", "console.log(order.items.length);"],
    ["$ kubectl get pods -n payments", "NAME              READY   STATUS    RESTARTS", "ledger-7c9f4      2/2     Running   0", "gateway-5d8b1     1/2     CrashLoop 14", "$ kubectl logs gateway-5d8b1 --tail=20"],
    ["server:", "  port: 8443", "  tls:", "    enabled: true", "    min_version: '1.2'", "logging:", "  level: warn", "  retention_days: 30"],
    ["fn checksum(bytes: &[u8]) -> u32 {", "    let mut sum = 0u32;", "    for b in bytes {", "        sum = sum.rotate_left(5) ^ u32::from(*b);", "    }", "    sum", "}"],
]
NOTICES = [
    ("お知らせ", "5月3日から5月6日までは休診とさせていただきます。急患の方は救急外来をご利用ください。", "info"),
    ("ご注意ください", "この操作を行うと、保存していない入力内容はすべて失われます。", "warn"),
    ("エラー", "ファイルの大きさが上限の25MBを超えています。分割してからもう一度お試しください。", "error"),
    ("完了しました", "申請を受け付けました。受付番号は HR-2026-04817 です。", "ok"),
    ("Maintenance window", "The service will be read-only on Sunday from 02:00 to 04:30 UTC.", "info"),
    ("Deprecated", "The v1 endpoint stops accepting requests on 30 June 2027.", "warn"),
    ("警報", "冷却水の流量が下限値を下回りました。ただちに現場を確認してください。", "error"),
    ("ヒント", "検索語を二重引用符で囲むと、語順どおりに一致する文書だけを探せます。", "ok"),
]
CHATS = [
    [("野口", "明日の3限、教室が変わったって聞いた？"), ("桑原", "え、知らない。どこになったの"), ("野口", "視聴覚室だって。プリントも忘れずに"), ("桑原", "助かった、ありがとう！")],
    [("配送センター", "お荷物は本日18時から20時の間にお届け予定です。"), ("お客様", "不在なので明日の午前に変更できますか"), ("配送センター", "承知しました。明日9時から12時で承りました。")],
    [("Maya", "Did the 2.4.1 hotfix go out?"), ("Jonas", "Yes, rolled to all regions at 14:20."), ("Maya", "Great. Error rate looks normal again."), ("Jonas", "I'll close the incident after one more hour.")],
    [("看護師長", "西5病棟、今夜の空床は3床です。"), ("当直医", "救急から1名、21時ごろ上がります。"), ("看護師長", "了解しました。個室を準備します。")],
    [("管理会社", "来週火曜の10時に給湯器の点検に伺います。"), ("入居者", "立会いは必要ですか？"), ("管理会社", "15分ほどですので、ご在宅をお願いします。")],
]
SMALL = [
    "本サービスの利用にあたっては、別に定める個人情報保護方針に同意したものとみなします。",
    "記載の内容は予告なく変更することがあります。最新の情報は窓口でご確認ください。",
    "キャンセルは利用日の3日前まで無料、前日は料金の50%、当日は100%を申し受けます。",
    "Prices exclude taxes and may vary by region. See the pricing page for details.",
    "(c) 2026 Contoso Health. All rights reserved. Unauthorised copying is prohibited.",
    "当院は臨床研修指定病院です。診療に研修医が同席することがありますのでご了承ください。",
    "天候や交通事情により、配達が遅れる場合があります。あらかじめご了承ください。",
]

# Sentences with a word to mark: (before, word, after).
MARKED = [
    ("提出の締切は", "4月18日（金）", "の正午です。遅れた場合は受け付けません。"),
    ("面会は", "1回15分まで", "とし、同時に入室できるのは2名までです。"),
    ("旧料金の", "月額 8,800円", "は、令和8年3月分をもって終了します。"),
    ("この薬は", "必ず食後", "に服用し、自己判断で中止しないでください。"),
    ("集合場所は", "正門前", "ではなく、体育館の入口に変更になりました。"),
    ("点検の結果、", "要修理", "と判定された設備は使用を停止します。"),
    ("契約の更新には", "連帯保証人の署名", "が必要です。"),
    ("時間外の申請は", "前日17時まで", "に上長へ提出すること。"),
    ("お届け先が", "離島・山間部", "の場合は、別途中継料がかかります。"),
    ("圧力が", "0.8MPa", "を超えたら、直ちに運転を止める。"),
    ("The endpoint ", "/v1/export", " will be removed in the next major release."),
    ("Set the timeout to ", "30 seconds", " before you start the migration."),
    ("Do not share your ", "recovery codes", " with anyone, including support staff."),
    ("欠席の連絡は", "午前8時まで", "に担任へ入れてください。"),
    ("アレルギーのある方は", "事前に申告", "してください。"),
    ("敷金は", "賃料の2か月分", "をお預かりします。"),
]

CHECKS = ["保険証を確認した", "問診票を受け取った", "アレルギーの有無を聞いた", "同意書に署名をもらった", "鍵を2本受け取った", "ガスの開栓に立ち会った", "通学定期の申請を出した", "上履きに記名した", "消火器の位置を確かめた", "緊急連絡先を登録した", "潤滑油を補充した", "安全カバーを元に戻した", "I have read the terms of service", "Send me product updates", "Remember this device", "Enable two-factor authentication"]
CHOICES = [("性別", ["男性", "女性", "回答しない"]), ("受診歴", ["初診", "再診"]), ("支払方法", ["口座振替", "クレジットカード", "コンビニ払い"]), ("通学方法", ["徒歩", "自転車", "電車・バス"]), ("間取りの希望", ["1LDK", "2LDK", "3LDK以上"]), ("配達時間帯", ["午前中", "14-16時", "18-20時"]), ("Plan", ["Free", "Team", "Enterprise"]), ("勤務形態", ["出社", "在宅", "併用"])]
LIST_TITLES = ["入院前の確認", "入居時チェックリスト", "新学期の準備", "始業前点検", "Account settings", "受付での確認事項", "申込内容の確認"]

# Screens: (title, [(label, kind, value or None, placeholder or None, options)])
FORMS = [
    ("診療予約", [("診察券番号", "input", "0048-2291", "8桁の番号", None), ("診療科", "select", "整形外科", None, CLINICS), ("希望日", "input", "2026/05/14", "年/月/日", None), ("担当医", "select", "指名なし", None, None), ("症状", "textarea", None, "いつから、どのような症状か", None), ("連絡先電話番号", "input", "090-5512-0387", "ハイフンあり", None)]),
    ("物件検索", [("沿線・駅", "input", "青葉台", "駅名を入力", None), ("賃料の上限", "select", "12万円", None, None), ("間取り", "select", "2LDK", None, LAYOUTS), ("専有面積", "input", "55", "㎡以上", None), ("築年数", "select", "10年以内", None, None), ("フリーワード", "input", None, "例：角部屋 南向き", None)]),
    ("休暇申請", [("社員番号", "input", "E-204417", None, None), ("休暇の種類", "select", "年次有給", None, LEAVE), ("開始日", "input", "2026/08/11", None, None), ("終了日", "input", "2026/08/15", None, None), ("理由", "textarea", "帰省のため", "任意", None), ("承認者", "select", "長谷川 蓮", None, None)]),
    ("集荷依頼", [("お問い合わせ番号", "input", None, "12桁の数字", None), ("集荷先住所", "input", "横浜市青葉区美しが丘3-14-2", None, None), ("荷物の個数", "input", "3", None, None), ("サイズ", "select", "100サイズ", None, None), ("希望時間帯", "select", "14-16時", None, None), ("品名", "input", "書籍", "例：衣類", None)]),
    ("Create account", [("Full name", "input", "Emily Carter", "First and last name", None), ("Work email", "input", None, "name@company.com", None), ("Country", "select", "Japan", None, None), ("Team size", "select", "11-50", None, None), ("Workspace URL", "input", "contoso-health", None, None)]),
    ("点検記録の登録", [("設備名", "select", "冷却塔ポンプB", None, PLANT), ("点検日", "input", "令和8年6月3日", None, None), ("軸受温度", "input", "61.5", "℃", None), ("振動値", "input", "2.8", "mm/s", None), ("所見", "textarea", None, "異常があれば記入", None), ("点検者", "input", "松尾 颯太", None, None)]),
    ("成績入力", [("学級", "select", "2年C組", None, CLASSES), ("科目", "select", "数学Ⅱ", None, SUBJECTS), ("出席番号", "input", "17", None, None), ("素点", "input", "82", "0〜100", None), ("所見", "input", None, "50字以内", None)]),
    ("Billing details", [("Card holder", "input", "LIAM O'BRIEN", None, None), ("Billing email", "input", "billing@northwind.example", None, None), ("Plan", "select", "Team (annual)", None, None), ("VAT number", "input", None, "Optional", None), ("Postal code", "input", "D02 XK75", None, None)]),
]
FORM_CHECKS = ["利用規約に同意する", "次回から入力を省く", "メールで通知を受け取る", "Keep me signed in", "駐車場つきのみ表示", "代理で申請する", "時間指定なしでも可"]
FORM_RADIO = [("区分", ["新規", "変更", "取消"]), ("Billing", ["Monthly", "Annual"]), ("受取方法", ["対面", "置き配", "宅配ボックス"]), ("判定", ["良", "要観察", "要修理"])]
BUTTONS = [["予約する", "戻る"], ["検索", "条件をクリア"], ["申請", "下書き保存", "取消"], ["Sign up"], ["Save changes", "Cancel"], ["登録"], ["次へ", "前へ"], ["送信する"]]
NAV = [["ホーム", "予約", "検査結果", "お知らせ"], ["Dashboard", "Projects", "Billing", "Settings"], ["物件を探す", "お気に入り", "閲覧履歴"], ["勤怠", "申請", "承認", "給与明細"]]

# Diagrams: names of steps by trade, and of the frames that hold them.
FLOWS = {
    "clinic": ["受付", "問診", "診察", "採血・検査", "画像診断", "処置", "会計", "処方箋発行", "次回予約", "薬の受け取り"],
    "haul": ["集荷", "一次仕分け", "幹線輸送", "到着店仕分け", "配達", "不在持戻り", "再配達受付", "受領印取得", "運賃精算"],
    "hire": ["応募受付", "書類選考", "適性検査", "一次面接", "最終面接", "内定通知", "入社手続き", "配属"],
    "web": ["Client", "CDN", "Load\nBalancer", "API\nGateway", "Auth\nService", "Order\nService", "Cache", "Queue", "Worker", "Object\nStorage", "Primary DB", "Read\nReplica"],
    "plant": ["原料受入", "計量", "混合", "加熱成形", "冷却", "外観検査", "梱包", "出荷判定", "製品倉庫"],
    "school": ["出願", "書類確認", "受験票発行", "筆記試験", "面接", "合否判定", "合格発表", "入学手続き"],
}
LANES = [["患者", "受付窓口", "診療部門"], ["荷主", "営業所", "ドライバー"], ["応募者", "人事部", "配属部門"], ["Customer", "Support", "Engineering"], ["保護者", "担任", "事務室"], ["製造課", "品質保証課"]]
LAYERS = [["プレゼンテーション層", "アプリケーション層", "データ層"], ["Edge", "Services", "Storage"], ["経営層", "管理部門", "現場部門", "協力会社"], ["利用者", "窓口システム", "基幹システム"]]
LINK_WORDS = ["承認", "差戻し", "gRPC", "JSON", "毎時", "要再検", "OK", "不合格", "event", "日次", "TCP 443", "依頼"]

# Charts.
CHART_CATS = [["内科", "外科", "小児科", "眼科", "整形外科", "皮膚科"], ["1年", "2年", "3年"], ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"], ["2021年度", "2022年度", "2023年度", "2024年度", "2025年度"], ["A棟", "B棟", "C棟", "D棟"], ["第1週", "第2週", "第3週", "第4週", "第5週"], ["1Q", "2Q", "3Q", "4Q"], ["1月", "2月", "3月", "4月", "5月", "6月", "7月", "8月"], ["厚木", "関西", "苫小牧", "福岡南", "仙台港"], ["Chrome", "Safari", "Edge", "Firefox"], ["20代", "30代", "40代", "50代", "60代以上"]]
CHART_SERIES = [["入院", "外来", "救急"], ["男子", "女子"], ["2025年", "2026年"], ["Plan", "Actual", "Forecast"], ["新規", "継続", "解約"], ["平日", "休日"], ["p50", "p95", "p99"], ["電力", "ガス", "水道"]]
CHART_TITLES = ["診療科別の延べ患者数", "学年別の平均点", "Requests per day", "年度別の入居率", "棟別の電力使用量", "週別の集荷個数", "Quarterly revenue (USD k)", "月別の時間外勤務", "拠点別の誤配件数", "Sessions by browser", "年代別の応募者数"]
CHART_UNITS = ["件数（件）", "人数（人）", "金額（千円）", "Latency (ms)", "使用量（kWh）", "Requests", "割合（%）"]
