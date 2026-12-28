"""Write the originals of the history-* cases.

A design (設計書) of a sheet of 40 screen items and one of 10 processes, kept
as a file of its own for each version, under names that do not tell their
order: five versions in one line, and two branches of the first with the
version that merged them. The files are committed; the script writes only
those missing, so delete one to write it again.

    python evals/weak-model/make_history_fixtures.py
"""
from pathlib import Path

import openpyxl
from openpyxl.styles import Font, PatternFill

HEADING = PatternFill("solid", fgColor="DDEBF7")
FOLDER = Path(__file__).resolve().parent / "cases" / "history-compare-two"

# 項目名, 型, 桁数, 必須, 説明
ITEMS = [
    ("受注番号", "文字", 10, "必須", "自動で採番する"),
    ("受注日", "日付", 8, "必須", "当日を初期値とする"),
    ("受注区分", "コード", 2, "必須", "通常・直送・預りから選ぶ"),
    ("得意先コード", "コード", 6, "必須", "得意先マスタから選ぶ"),
    ("得意先名", "文字", 40, "任意", "得意先コードから表示する"),
    ("得意先担当者", "文字", 20, "任意", "手入力とする"),
    ("電話番号", "文字", 15, "任意", "ハイフンを含めて入力する"),
    ("FAX番号", "文字", 15, "任意", "注文請書の送信先とする"),
    ("担当者コード", "コード", 5, "必須", "ログイン者を初期値とする"),
    ("担当部署", "コード", 4, "必須", "担当者コードから表示する"),
    ("納品先コード", "コード", 6, "任意", "納品先マスタから選ぶ"),
    ("納品先名", "文字", 40, "任意", "納品先コードから表示する"),
    ("納品先住所", "文字", 100, "任意", "納品先コードから表示する"),
    ("納期", "日付", 8, "必須", "受注日の3営業日後とする"),
    ("納品時間帯", "コード", 1, "任意", "午前・午後・指定なしから選ぶ"),
    ("出荷倉庫", "コード", 3, "必須", "納品先の地域から決める"),
    ("運送会社", "コード", 3, "任意", "出荷倉庫の既定を表示する"),
    ("商品コード", "コード", 8, "必須", "商品マスタから選ぶ"),
    ("商品名", "文字", 60, "任意", "商品コードから表示する"),
    ("数量", "数値", 7, "必須", "1以上の整数とする"),
    ("単位", "コード", 2, "必須", "商品マスタの単位とする"),
    ("単価", "数値", 9, "必須", "得意先別単価を優先する"),
    ("値引率", "数値", 3, "任意", "百分率で入力する"),
    ("金額", "数値", 12, "必須", "数量と単価から計算する"),
    ("合計金額", "数値", 13, "必須", "明細の金額を合計する"),
    ("支払条件", "コード", 2, "必須", "得意先マスタの条件とする"),
    ("請求先コード", "コード", 6, "必須", "得意先コードを初期値とする"),
    ("締日", "数値", 2, "必須", "請求先マスタから表示する"),
    ("回収方法", "コード", 1, "必須", "振込・手形・現金から選ぶ"),
    ("見積番号", "文字", 10, "任意", "見積から作成したときに表示する"),
    ("客先注文番号", "文字", 20, "任意", "得意先の注文書の番号とする"),
    ("承認状態", "コード", 1, "必須", "申請中・承認済・差戻しとする"),
    ("承認者", "コード", 5, "任意", "承認したときに記録する"),
    ("承認日", "日付", 8, "任意", "承認したときに記録する"),
    ("出荷状態", "コード", 1, "必須", "未出荷・一部出荷・出荷済とする"),
    ("売上計上日", "日付", 8, "任意", "出荷日とする"),
    ("登録者", "コード", 5, "必須", "自動で記録する"),
    ("登録日時", "日時", 14, "必須", "自動で記録する"),
    ("更新日時", "日時", 14, "必須", "自動で記録する"),
    ("備考", "文字", 200, "任意", "社内向けの連絡を書く"),
]
PROCESSES = [
    ("受注登録", "入力内容を検査して受注を登録する"),
    ("受注変更", "出荷前の受注だけを変更できる"),
    ("受注取消", "理由を入力して取り消す"),
    ("承認依頼", "合計金額が100万円以上のとき上長へ回す"),
    ("在庫引当", "登録と同時に在庫を引き当てる"),
    ("出荷指示", "承認済の受注を倉庫へ送る"),
    ("注文請書", "PDFで出力する"),
    ("一覧照会", "受注日と得意先で絞り込む"),
    ("CSV出力", "一覧の内容をCSVに保存する"),
    ("月次集計", "得意先ごとに月末に集計する"),
]


class Design:
    def __init__(self, items=ITEMS, processes=PROCESSES):
        self.items = [list(row) for row in items]
        self.processes = [list(row) for row in processes]

    def copy(self):
        return Design(self.items, self.processes)

    def set(self, name, column, value):
        at = {"桁数": 2, "必須": 3, "説明": 4}[column]
        next(row for row in self.items if row[0] == name)[at] = value
        return self

    def add(self, after, row):
        at = next(n for n, known in enumerate(self.items) if known[0] == after)
        self.items.insert(at + 1, list(row))
        return self

    def remove(self, name):
        self.items = [row for row in self.items if row[0] != name]
        return self

    def process(self, name, text):
        next(row for row in self.processes if row[0] == name)[1] = text
        return self

    def save(self, name):
        target = FOLDER / name
        if target.is_file():
            return
        book = openpyxl.Workbook()
        cover = book.active
        cover.title = "表紙"
        cover["A1"] = "受注登録画面 設計書"
        cover["A1"].font = Font(bold=True, size=16)
        cover["A3"], cover["B3"] = "システム名", "受注管理システム"
        for title, heading, rows, widths in (
            ("画面項目", ["No", "項目名", "型", "桁数", "必須", "説明"], self.items, (6, 18, 8, 8, 8, 40)),
            ("処理概要", ["No", "処理名", "内容"], self.processes, (6, 16, 50)),
        ):
            sheet = book.create_sheet(title)
            for column, value in enumerate(heading, 1):
                cell = sheet.cell(1, column, value)
                cell.font, cell.fill = Font(bold=True), HEADING
            for number, row in enumerate(rows, 1):
                sheet.append([number, *row])
            for column, width in zip("ABCDEF", widths):
                sheet.column_dimensions[column].width = width
        target.parent.mkdir(parents=True, exist_ok=True)
        book.save(target)
        print(target.name)


def main():
    first = Design()
    second = (first.copy()
              .add("支払条件", ("与信限度額", "数値", 10, "任意", "超えたときに警告する"))
              .set("納品先住所", "桁数", 120)
              .set("備考", "説明", "注文請書にも印字する"))
    third = (second.copy().set("与信限度額", "桁数", 12).remove("FAX番号")
             .process("在庫引当", "承認後に在庫を引き当てる"))
    fourth = (third.copy().set("与信限度額", "必須", "必須")
              .add("電話番号", ("メールアドレス", "文字", 80, "任意", "注文請書の送信先とする")))
    fifth = fourth.copy().set("納品先住所", "桁数", 200)
    for name, design in (("20260101_設計書XXX.xlsx", first), ("YYY対応版_設計書.xlsx", second),
                         ("2026年度10月_設計書.xlsx", third), ("性能改善_設計書.xlsx", fourth),
                         ("設計書_確認用.xlsx", fifth)):
        design.save(name)

    a = (first.copy().set("単価", "桁数", 11)
         .add("値引率", ("消費税率", "数値", 3, "必須", "商品の税区分から決める")))
    a_later = (a.copy().set("支払条件", "説明", "受注ごとに変更できる")
               .set("電話番号", "桁数", 20))
    b = (first.copy().set("単価", "桁数", 10).set("納期", "説明", "受注日の翌営業日とする")
         .set("担当者コード", "桁数", 8).remove("電話番号"))
    # Holds 単価 of A, 納期 and the removal of 電話番号 of B; leaves out 支払条件
    # of A and 担当者コード of B, and changes 合計金額 itself.
    merged = (a.copy().set("納期", "説明", "受注日の翌営業日とする").remove("電話番号")
              .set("合計金額", "説明", "明細の金額と消費税を合計する"))
    for name, design in (("設計書.xlsx", first), ("A案件_設計書.xlsx", a),
                         ("A案件_設計書_修正.xlsx", a_later), ("B案件_設計書.xlsx", b),
                         ("統合_設計書.xlsx", merged)):
        design.save(name)


if __name__ == "__main__":
    main()
