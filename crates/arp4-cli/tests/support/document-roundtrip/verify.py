"""Independently inspect retained test output using openpyxl."""
import sys
from copy import copy
from pathlib import Path

from openpyxl import load_workbook


def main():
    root = Path(sys.argv[1])
    original = load_workbook(root / "order.xlsx")
    result = load_workbook(root / ".arp/cache/export/order-updated.xlsx")
    before, after = original["受注"], result["受注"]
    expected = {
        "A2": "変更後の商品 & <確認>\n二行目",
        "B2": 7,
        "C2": 1500.25,
        "D2": True,
        "E2": "=B2*C2",
        "F2": "=SUM(1,2)",
    }
    for address, value in expected.items():
        assert after[address].value == value, address
    assert after["D2"].data_type == "b"
    assert after["F2"].data_type == "s"
    assert after["E2"].data_type == "f"
    assert after["E3"].value == before["E3"].value
    for row in before:
        for cell in row:
            updated = after[cell.coordinate]
            if cell.coordinate not in expected:
                assert updated.value == cell.value, cell.coordinate
            assert copy(updated.font) == copy(cell.font), cell.coordinate
            assert copy(updated.fill) == copy(cell.fill), cell.coordinate
            assert updated.number_format == cell.number_format, cell.coordinate
    assert result.sheetnames == original.sheetnames
    assert list(result["保持"].values) == list(original["保持"].values)
    assert str(after.merged_cells) == str(before.merged_cells)
    assert after.freeze_panes == before.freeze_panes
    assert str(after.print_area) == str(before.print_area)
    assert after.column_dimensions["A"].width == before.column_dimensions["A"].width
    assert result.calculation.fullCalcOnLoad
    assert result.calculation.forceFullCalc
    print("PASS: cell values/types, formulas, unchanged cells/sheet, styles, layout, recalculation flags")


if __name__ == "__main__":
    main()
