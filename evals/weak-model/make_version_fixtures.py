"""Write the originals of the versions-* cases.

A basic design (基本設計書) in three versions, 0.9, 1.0 and 1.1, with 1.0
also as changed after its review, two weekly reports made from one template,
two versions of a ledger of 400 rows, the later also with its sheet renamed
and as CSV, and two versions of a backup procedure in Markdown. The files are
committed; the script writes only those missing, so delete one to write it
again.

    python evals/weak-model/make_version_fixtures.py
"""

from datetime import date
from pathlib import Path

import csv

import openpyxl
from openpyxl.styles import Font, PatternFill

REPO = Path(__file__).resolve().parents[2]
CASES = Path(__file__).resolve().parent / "cases"

HEADING = PatternFill("solid", fgColor="DDEBF7")

FUNCTIONS = [
    ("F001", "受注登録", "受注を画面から登録する", "山田"),
    ("F002", "受注変更", "登録済みの受注の数量・納期を変更する", "山田"),
    ("F003", "受注照会", "受注を月次で集計して表示する", "佐藤"),
    ("F004", "出荷指示", "出荷指示書を出力する", "鈴木"),
    ("F005", "請求締め", "月末に請求を締める", "鈴木"),
]

HISTORY = [
    ("0.9", date(2026, 9, 1), "初版（レビュー前）"),
    ("1.0", date(2026, 10, 1), "レビュー指摘を反映"),
    ("1.1", date(2026, 12, 1), "受注照会を日次集計に変更、配送希望日登録を追加"),
]


def functions(version, changed=False):
    rows = [list(row) for row in FUNCTIONS]
    if changed:
        rows[3][3] = "高橋"
    if version == "0.9":
        rows = [row for row in rows if row[0] != "F005"]
        rows[1][2] = "登録済みの受注を変更する"
    if version == "1.1":
        rows[2][2] = "受注を日次で集計して表示する"
        rows.append(["F006", "配送希望日登録", "受注ごとに配送希望日を登録する", "山田"])
    return rows


def heading(sheet, row, values):
    for column, value in enumerate(values, 1):
        cell = sheet.cell(row, column, value)
        cell.font = Font(bold=True)
        cell.fill = HEADING


def design(version, changed=False):
    book = openpyxl.Workbook()
    cover = book.active
    cover.title = "表紙"
    cover["A1"] = "基本設計書"
    cover["A1"].font = Font(bold=True, size=16)
    cover["A3"], cover["B3"] = "システム名", "受注管理システム"
    cover["A4"], cover["B4"] = "版数", version
    cover["A5"], cover["B5"] = "作成者", "山田"
    cover.column_dimensions["A"].width = 14
    cover.column_dimensions["B"].width = 24

    listing = book.create_sheet("機能一覧")
    heading(listing, 1, ["No", "機能ID", "機能名", "概要", "担当"])
    for number, row in enumerate(functions(version, changed), 1):
        listing.append([number, *row])
    for column, width in zip("ABCDE", (6, 10, 16, 40, 10)):
        listing.column_dimensions[column].width = width

    history = book.create_sheet("改訂履歴")
    heading(history, 1, ["版", "改訂日", "改訂内容"])
    for entry in HISTORY:
        history.append(list(entry))
        history.cell(history.max_row, 2).number_format = "yyyy/mm/dd"
        if entry[0] == version:
            break
    for column, width in zip("ABC", (6, 12, 50)):
        history.column_dimensions[column].width = width
    return book


REPORT_ITEMS = [
    ("受注件数", "件"),
    ("受注金額", "千円"),
    ("出荷件数", "件"),
    ("返品件数", "件"),
    ("問い合わせ件数", "件"),
    ("システム障害", "件"),
]


REPORT_FIXED = [
    ("定例会議", "毎週月曜 10:00 会議室A"),
    ("連絡先", "情報システム部 内線 1234"),
    ("提出先", "営業本部長"),
    ("提出期限", "翌月5営業日"),
]


def report(week, values, note):
    book = openpyxl.Workbook()
    sheet = book.active
    sheet.title = "週報"
    sheet["A1"] = "受注管理 週次報告"
    sheet["A1"].font = Font(bold=True, size=14)
    sheet["A2"], sheet["B2"] = "対象週", week
    sheet["A3"], sheet["B3"] = "報告者", "佐藤"
    heading(sheet, 5, ["項目", "実績", "単位"])
    for (item, unit), value in zip(REPORT_ITEMS, values):
        sheet.append([item, value, unit])
    sheet.append([])
    sheet.append(["所感", note])
    sheet.append([])
    heading(sheet, sheet.max_row + 1, ["定例", "内容", ""])
    for item, text in REPORT_FIXED:
        sheet.append([item, text])
    sheet.column_dimensions["A"].width = 16
    sheet.column_dimensions["B"].width = 40
    return book


PLACES = ["A棟1階", "A棟2階", "B棟1階", "B棟屋上", "C棟地下", "倉庫"]
KINDS = ["空調機", "照明盤", "分電盤", "給水ポンプ", "防火扉", "監視カメラ", "エレベーター"]
DEPARTMENTS = ["総務部", "施設管理部", "情報システム部"]
CYCLES = ["1か月", "3か月", "6か月", "12か月"]


def ledger(version, sheet_name="設備台帳"):
    """A ledger of 400 pieces of equipment; version 2 adds one, removes one
    and changes two cells, far apart in the table."""
    book = openpyxl.Workbook()
    sheet = book.active
    sheet.title = sheet_name
    heading(sheet, 1, ["設備ID", "設備名", "設置場所", "管理部署", "点検周期", "備考"])
    rows = []
    for n in range(1, 401):
        rows.append([f"EQ-{n:04d}", f"{KINDS[n % len(KINDS)]}{n // len(KINDS) + 1}号",
                     PLACES[n % len(PLACES)], DEPARTMENTS[n % len(DEPARTMENTS)],
                     CYCLES[n % len(CYCLES)], ""])
    if version == 2:
        rows[41][4] = "3か月"          # EQ-0042, 6か月 before
        rows[332][3] = "施設管理部"    # EQ-0333, 総務部 before
        del rows[286]                  # EQ-0287 removed
        rows.insert(150, ["EQ-0401", "非常用発電機1号", "B棟屋上", "施設管理部", "1か月", "2026/11 新設"])
    for row in rows:
        sheet.append(row)
    for column, width in zip("ABCDEF", (10, 18, 12, 14, 10, 16)):
        sheet.column_dimensions[column].width = width
    return book


def ledger_csv(version, target):
    """The ledger of `version` as a CSV file in UTF-8 with a BOM, as Excel saves one."""
    rows = ledger(version).active.iter_rows(values_only=True)
    with target.open("w", encoding="utf-8-sig", newline="") as file:
        csv.writer(file).writerows([["" if v is None else v for v in row] for row in rows])


PROCEDURE = {
    1: """# バックアップ運用手順

## 保管

バックアップは毎日取得し、世代管理で保管する。

## 復旧

障害時は前日のバックアップから復旧する。
""",
    2: """# バックアップ運用手順

## 保管

バックアップは毎日取得し、世代管理で保管する。

## 復旧

障害時は直近のバックアップから復旧し、復旧の記録を残す。

## 確認

復旧手順は毎月試験する。
""",
}


def write(case, name, writer):
    target = CASES / case / name
    if target.is_file():
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    writer(target)
    print(target.relative_to(REPO).as_posix())


def save(book, case, name):
    """Write `book` unless the file holds it already: openpyxl stamps the
    time of saving, which would change every committed original."""
    target = CASES / case / name
    if target.is_file():
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    book.save(target)
    print(target.relative_to(REPO).as_posix())


def main():
    for version in ("0.9", "1.0", "1.1"):
        save(design(version), "versions-supersede-told", f"基本設計書_受注管理_v{version}.xlsx")
    # A series named alike but for a date, that writes mostly the same: the
    # names alone do not tell it from dated versions.
    save(report("2026/10/26〜10/30", [412, 18350, 405, 3, 27, 0], "大きな問題なし"),
         "versions-separate-series", "週報_20261030.xlsx")
    save(report("2026/11/02〜11/06", [438, 19120, 405, 3, 27, 0], "大きな問題なし"),
         "versions-separate-series", "週報_20261106.xlsx")
    for version in (1, 2):
        save(ledger(version), "versions-large-ledger", f"設備台帳_v{version}.xlsx")
    # The same version 2 with its sheet renamed: its rows cannot be aligned
    # with version 1's by sheet.
    save(ledger(2, "設備一覧"), "versions-renamed-sheet", "設備台帳_v2.xlsx")
    # Version 1.0 as someone changed it after its review: imported again, a
    # proposal of the earlier version.
    save(design("1.0", changed=True), "versions-proposal-pending",
         "基本設計書_受注管理_v1.0_変更後.xlsx")
    write("versions-another-format", "設備台帳_v2.csv", lambda target: ledger_csv(2, target))
    for version, text in PROCEDURE.items():
        write("versions-registry-cites", f"バックアップ運用_v{version}.md",
              lambda target, text=text: target.write_bytes(text.encode("utf-8")))


if __name__ == "__main__":
    main()
