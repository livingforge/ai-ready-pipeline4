//! Frozen development / holdout layouts. Not accessible to blind interpreters.
use super::{Sheet, Table, range};
use serde_json::json;

const HEADERS: &[&str] = &["項番", "対象・条件", "処理／操作", "期待結果・制約"];
fn records() -> Vec<Vec<&'static str>> {
    vec![
        vec!["TC-510", "在庫10・受注10", "引当を確定", "成功。有効在庫0"],
        vec![
            "TC-511",
            "在庫9・受注10",
            "同じ操作",
            "保留。部分引当しない",
        ],
        vec!["TC-512", "取消済み", "同一受付キーで再送", "二重解除しない"],
        vec![
            "TC-513",
            "DB接続切断",
            "更新中に切断",
            "全更新をロールバック",
        ],
        vec![
            "TC-514",
            "納期未指定",
            "希望納期を空欄で登録",
            "最短営業日を設定",
        ],
        vec![
            "TC-515",
            "得意先000001",
            "文字列として照会",
            "先頭ゼロを保持",
        ],
    ]
}
fn add(
    s: &mut Sheet,
    row: usize,
    column: usize,
    widths: &[usize],
    data: &[Vec<&str>],
    title: &str,
) -> usize {
    let id = format!("table-{}", s.tables.len() + 1);
    s.table(Table {
        id: &id,
        title,
        row,
        column,
        widths,
        headers: HEADERS,
        records: data,
        tall: true,
        split: false,
        grouped: false,
    })
}
fn restyle(s: &mut Sheet, begin: usize, end: usize, header: usize, data: usize) {
    for ((r, _), (_, style)) in &mut s.cells {
        if *r >= begin && *r < end {
            *style = if *style == 2 {
                header
            } else if *style == 3 || *style == 4 {
                data
            } else {
                *style
            };
        }
    }
}
fn note(s: &mut Sheet, row: usize, text: &str) {
    s.text(row, 1, 2, 24, text, 0);
}

pub(super) fn development() -> Vec<(String, Vec<Sheet>)> {
    let rows = records();
    let mut borderless = Sheet::new(
        "入力チェック",
        "入力チェック設計（文章と罫線なし一覧の混在）",
        "QA-21",
    );
    note(
        &mut borderless,
        6,
        "対象は国内営業。下の一覧は項番ごとの入力チェック仕様。注記は一覧の外に記載する。",
    );
    let end = add(
        &mut borderless,
        10,
        2,
        &[3, 5, 7, 8],
        &rows,
        "登録時の検証一覧",
    );
    restyle(&mut borderless, 11, end, 1, 0);
    borderless.tables[0]["features"]["borderless"] = json!(true);
    note(
        &mut borderless,
        end + 2,
        "※『同じ操作』は直前ケースの操作を指す。エラーでも入力値を保持する。",
    );

    let mut crossing = Sheet::new(
        "競合試験",
        "結合行の途中で印刷ページが変わる試験仕様",
        "QA-22",
    );
    let end = add(&mut crossing, 8, 1, &[3, 7, 7, 7], &rows, "排他制御と復旧");
    crossing.breaks.push(10); // First record spans rows 10:11.
    restyle(&mut crossing, 9, end, 4, 3); // Header distinguished by fill, not bold.
    crossing.tables[0]["features"]["merged_page_break"] = json!(true);
    crossing.tables[0]["features"]["manual_page_break"] = json!(true);
    note(
        &mut crossing,
        end + 2,
        "※TC-510の明細は改ページをまたぐが、一つのケースとして実施する。",
    );

    let mut pages = vec![];
    for (i, (name, part)) in [("試験一覧", &rows[..3]), ("試験一覧_続紙", &rows[3..])]
        .into_iter()
        .enumerate()
    {
        let mut s = Sheet::new(name, "異常系試験一覧", "QA-23");
        note(
            &mut s,
            6,
            if i == 0 {
                "一覧番号 QA-23。TC-512の次はシート『試験一覧_続紙』に続く。"
            } else {
                "一覧番号 QA-23（続紙）。前シートTC-512に続く明細。別試験群ではない。"
            },
        );
        add(&mut s, 10, 1, &[4, 6, 6, 8], part, "異常系ケース一覧");
        s.tables[0]["continuation_group"] = json!("QA-23");
        s.tables[0]["features"]["cross_sheet_continuation"] = json!(true);
        pages.push(s);
    }

    let mut drift = Sheet::new("処理明細", "途中で論理列のセル幅が変わる処理定義", "DD-24");
    let end = add(
        &mut drift,
        7,
        1,
        &[3, 5, 8, 8],
        &rows[..3],
        "引当・取消処理の明細",
    );
    let second = end + 2;
    let finish = add(&mut drift, second, 1, &[3, 8, 5, 8], &rows[3..], "");
    let lower = drift.tables.pop().unwrap();
    drift.tables[0]["records"]
        .as_array_mut()
        .unwrap()
        .extend(lower["records"].as_array().unwrap().clone());
    drift.tables[0]["repeated_headers"] = lower["header_regions"].clone();
    for (index, record) in drift.tables[0]["records"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        record["record"] = json!(index + 1);
    }
    drift.tables[0]["range"] = json!(range(7, 1, finish - 7, 24));
    drift.tables[0]["features"]["column_width_change"] = json!(true);
    note(
        &mut drift,
        finish + 2,
        "※上下の明細は同じ一覧。長文の条件欄に合わせ、後半だけ列幅を変更した。",
    );
    vec![
        ("D01_罫線なし設計.xlsx".into(), vec![borderless]),
        ("D02_結合改ページ.xlsx".into(), vec![crossing]),
        ("D03_別シート続表.xlsx".into(), pages),
        ("D04_途中列幅変更.xlsx".into(), vec![drift]),
    ]
}

pub(super) fn holdout() -> Vec<(String, Vec<Sheet>)> {
    let rows = records();
    // Different composition: staggered, borderless and bordered tables share physical rows.
    let mut staggered = Sheet::new("移行対照", "移行リハーサル：事前検証と復旧検証", "MG-81");
    let left = add(&mut staggered, 7, 1, &[2, 3, 3, 3], &rows[..3], "事前検証");
    let right = add(
        &mut staggered,
        11,
        14,
        &[2, 3, 3, 3],
        &rows[3..],
        "復旧検証",
    );
    for ((r, c), (_, style)) in &mut staggered.cells {
        if *r >= 8 && *r < left && *c <= 11 {
            *style = if *style == 2 { 1 } else { 0 };
        }
        if *r >= 12 && *r < right && *c >= 14 && *style == 2 {
            *style = 4;
        }
    }
    for t in &mut staggered.tables {
        t["features"]["staggered_side_by_side"] = json!(true);
    }
    note(
        &mut staggered,
        right + 2,
        "※左右は独立した試験群。行の高さや上下位置からケースを対応付けない。",
    );

    // A caption-like string inside a merged data cell must not split a table.
    let mut interrupted = Sheet::new("復旧手順", "障害復旧の手順と期待結果", "OP-82");
    let mut lengthy = rows.clone();
    lengthy[2] = vec![
        "TC-512",
        "取消済み\n再送受付済み",
        "復旧手順\n同一受付キーで再送\n再送結果を照合",
        "二重解除しない\n更新件数は0",
    ];
    let end = add(
        &mut interrupted,
        9,
        3,
        &[3, 5, 7, 7],
        &lengthy,
        "復旧確認一覧",
    );
    restyle(&mut interrupted, 10, end, 1, 0);
    interrupted.breaks.push(15); // Third data record occupies 15:16 after the decorative row.
    interrupted.tables[0]["features"]["borderless_merged_page_break"] = json!(true);
    interrupted.tables[0]["features"]["manual_page_break"] = json!(true);
    note(
        &mut interrupted,
        end + 2,
        "※操作セル内の『復旧手順』は明細本文であり、新しい一覧の見出しではない。",
    );

    // Continuation changes column order and horizontal origin, with headers repeated explicitly.
    let mut pages = vec![];
    let mut first = Sheet::new("受入チェック前半", "受入判定チェックリスト", "AC-83");
    note(
        &mut first,
        6,
        "チェックリストAC-83。後半は『受入チェック後半』に続く。項番を通して管理する。",
    );
    add(&mut first, 9, 2, &[3, 6, 7, 7], &rows[..3], "受入条件一覧");
    let mut second = Sheet::new(
        "受入チェック後半",
        "受入判定チェックリスト（続紙）",
        "AC-83",
    );
    note(
        &mut second,
        6,
        "AC-83の続紙。後半は処理／操作と対象・条件の列順が逆。列名を確認すること。",
    );
    let reordered: Vec<_> = rows[3..]
        .iter()
        .map(|r| vec![r[0], r[2], r[1], r[3]])
        .collect();
    second.table(Table {
        id: "table-1",
        title: "受入条件一覧（続き）",
        row: 10,
        column: 1,
        widths: &[3, 8, 5, 8],
        headers: &["項番", "処理／操作", "対象・条件", "期待結果・制約"],
        records: &reordered,
        tall: false,
        split: false,
        grouped: true,
    });
    for s in [&mut first, &mut second] {
        s.tables[0]["continuation_group"] = json!("AC-83");
        s.tables[0]["features"]["reordered_continuation"] = json!(true);
    }
    pages.push(first);
    pages.push(second);

    // Several visually separated body bands under one header; no repeated headings to rescue them.
    let mut sparse = Sheet::new("条件分岐", "バッチ処理：疎な条件表と欄外説明", "BT-84");
    let end = add(
        &mut sparse,
        12,
        1,
        &[4, 5, 7, 8],
        &rows,
        "分岐条件と実行処理",
    );
    // Relocate lower records without changing their meaning. Mapping is applied to all metadata.
    shift_rows(&mut sparse, 17, 3);
    restyle(&mut sparse, 13, end + 3, 0, 0); // No bold or border on the header either.
    sparse.tables[0]["features"]["sparse_plain_header"] = json!(true);
    note(
        &mut sparse,
        6,
        "上部は運用説明。分岐条件表では項番、対象・条件、処理／操作、期待結果・制約の順に読む。",
    );
    note(
        &mut sparse,
        end + 6,
        "※途中の空行は作業メモ記入用。TC-510からTC-515まで同じ条件表。集計行ではない。",
    );
    vec![
        ("H01_段違い比較表.xlsx".into(), vec![staggered]),
        ("H02_無罫線復旧手順.xlsx".into(), vec![interrupted]),
        ("H03_列順変更続紙.xlsx".into(), pages),
        ("H04_疎な条件表.xlsx".into(), vec![sparse]),
    ]
}

fn shift_rows(s: &mut Sheet, at: usize, delta: usize) {
    fn coordinate(a: &str, at: usize, delta: usize) -> String {
        let n = a.find(|c: char| c.is_ascii_digit()).unwrap();
        let r: usize = a[n..].parse().unwrap();
        format!("{}{}", &a[..n], if r >= at { r + delta } else { r })
    }
    fn reference(a: &str, at: usize, delta: usize) -> String {
        a.split(':')
            .map(|a| coordinate(a, at, delta))
            .collect::<Vec<_>>()
            .join(":")
    }
    s.cells = std::mem::take(&mut s.cells)
        .into_iter()
        .map(|((r, c), v)| ((if r >= at { r + delta } else { r }, c), v))
        .collect();
    for m in &mut s.merges {
        *m = reference(m, at, delta);
    }
    for t in &mut s.tables {
        t["range"] = json!(reference(t["range"].as_str().unwrap(), at, delta));
        for key in ["header_regions", "repeated_headers"] {
            for r in t[key].as_array_mut().unwrap() {
                *r = json!(reference(r.as_str().unwrap(), at, delta));
            }
        }
        for row in t["records"].as_array_mut().unwrap() {
            for f in row["fields"].as_array_mut().unwrap() {
                for key in ["anchor", "range"] {
                    f[key] = json!(reference(f[key].as_str().unwrap(), at, delta));
                }
            }
        }
    }
    s.last_row += delta;
}
