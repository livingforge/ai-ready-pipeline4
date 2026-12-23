"""Write the original of the heading-levels-question and heading-levels-list
cases.

A data item list laid out as the Digital Agency's 基本データリスト are: a title,
then two heading rows, where データ項目ID is over two columns (the group code
and the item number) and グループ and クラス分類 are merged over the headings of
their own columns below them. Values of neighbouring columns differ, so an
answer that takes a value from the wrong column is wrong. The file is
committed; run this again only to change its shape, and update the expected
values in the cases' check.py with it.

    python evals/weak-model/make_heading_levels_fixture.py
"""

from pathlib import Path

import openpyxl
from openpyxl.styles import Border, Font, PatternFill, Side

TARGET = Path(__file__).resolve().parent / "cases" / "heading-levels-question" / "datalist.xlsx"
ITEMS = 150
NAMES = ["宛名番号", "氏名", "生年月日", "住所", "電話番号", "勤務先名", "勤務先_宛名番号",
         "滞納額", "納期限", "督促日", "催告日", "分納回数", "納付額", "処分区分", "担当者"]
GROUPS = ["滞納者情報管理", "滞納額管理", "納付管理", "処分管理"]
LV1 = ["滞納者", "滞納額", "納付", "処分"]
LV2 = ["共通", "個人情報", "法人", "金額", "日付"]
TYPES = ["X", "N", "DATE", "9"]


def item(number):
    """The values of item `number` (1-based), by heading."""
    name = NAMES[(number - 1) % len(NAMES)]
    if number > len(NAMES):
        name = f"{name}_{(number - 1) // len(NAMES) + 1}"
    return {
        "group": "015",
        "id": f"{number:05d}",
        "name": name,
        "group_name": GROUPS[(number * 3) % len(GROUPS)],
        "key": "○" if number % 5 == 1 else None,
        "foreign": "○" if number % 3 == 1 else None,
        "lv1": LV1[(number * 7) % len(LV1)],
        "lv2": LV2[(number * 11) % len(LV2)],
        "lv3": f"区分{number % 4}" if number % 2 == 0 else None,
        "type": TYPES[(number * 5) % len(TYPES)],
        "digits": (number * 13) % 60 + 1,
        "required": ["必須", "任意", "条件付き必須"][number % 3],
        "note": "第2.0版にて追加" if number % 9 == 0 else None,
    }


def main():
    book = openpyxl.Workbook()
    sheet = book.active
    sheet.title = "基本データリスト"
    sheet["A1"] = "■基本データリスト（滞納管理）【第11.0版】"
    sheet["A1"].font = Font(bold=True, size=14)
    top = ["データ項目ID", None, "データ項目", "グループ", None, None, "クラス分類", None, None,
           "データ型", "桁数", "データ出力条件", "備考"]
    lower = [None, None, None, "名称", "主キー", "外部キー", "Lv1", "Lv2", "Lv3",
             None, None, None, None]
    for column, text in enumerate(top, start=2):
        sheet.cell(3, column, text)
    for column, text in enumerate(lower, start=2):
        sheet.cell(4, column, text)
    for merged in ["B3:C4", "D3:D4", "E3:G3", "H3:J3", "K3:K4", "L3:L4", "M3:M4", "N3:N4"]:
        sheet.merge_cells(merged)
    for number in range(1, ITEMS + 1):
        i = item(number)
        sheet.append([None, i["group"], i["id"], i["name"], i["group_name"], i["key"], i["foreign"],
                      i["lv1"], i["lv2"], i["lv3"], i["type"], i["digits"], i["required"], i["note"]])
    thin = Side(style="thin")
    fill = PatternFill("solid", fgColor="CCE5FF")
    for row in sheet.iter_rows(min_row=3, max_row=ITEMS + 4, min_col=2, max_col=14):
        for cell in row:
            cell.border = Border(left=thin, right=thin, top=thin, bottom=thin)
            if cell.row <= 4:
                cell.fill = fill
                cell.font = Font(bold=True)
    for column, width in zip("BCDEFGHIJKLMN", [6, 8, 18, 16, 7, 8, 10, 10, 8, 8, 6, 14, 18]):
        sheet.column_dimensions[column].width = width
    TARGET.parent.mkdir(parents=True, exist_ok=True)
    book.save(TARGET)


if __name__ == "__main__":
    main()
