"""Write the original of the large-workbook cases.

A ledger of 2,000 orders and 200 customers: large enough that reading a whole
sheet costs far more context than finding the one row a request names. The file
is committed; run this again only to change its shape, and update the expected
values in the cases' check.py with it.

    python evals/weak-model/make_large_workbook_fixture.py
"""

from pathlib import Path

import openpyxl

CASES = Path(__file__).resolve().parent / "cases"
ORDERS = 2000
CUSTOMERS = 200


def order(number):
    """The values of order `number` (1-based), other than the formula of 金額."""
    return {
        "受注番号": f"SO-{number:05d}",
        "顧客コード": f"C{(number * 31) % CUSTOMERS + 1:04d}",
        "商品": f"商品-{(number * 13) % 500:04d}",
        "数量": (number * 7) % 190 + 11,
        "単価": ((number * 37) % 90 + 10) * 10,
        "備考": "分納" if number % 17 == 0 else None,
    }


def main():
    book = openpyxl.Workbook()
    orders = book.active
    orders.title = "受注明細"
    orders.append(["受注番号", "顧客コード", "商品", "数量", "単価", "金額", "備考"])
    for number in range(1, ORDERS + 1):
        o = order(number)
        row = number + 1
        orders.append([o["受注番号"], o["顧客コード"], o["商品"], o["数量"], o["単価"],
                       f"=D{row}*E{row}", o["備考"]])
    customers = book.create_sheet("顧客")
    customers.append(["顧客コード", "顧客名", "地域", "担当"])
    regions = ["北海道", "東北", "関東", "中部", "近畿", "中国", "四国", "九州"]
    for number in range(1, CUSTOMERS + 1):
        customers.append([f"C{number:04d}", f"顧客{number:03d}株式会社", regions[number % 8],
                          f"担当{number % 12 + 1:02d}"])
    for case in ("large-workbook-question", "large-workbook-edit", "large-workbook-bulk-edit",
                 "large-workbook-conditional-edit"):
        target = CASES / case / "ledger.xlsx"
        target.parent.mkdir(parents=True, exist_ok=True)
        book.save(target)
        print(target.as_posix())


if __name__ == "__main__":
    main()
