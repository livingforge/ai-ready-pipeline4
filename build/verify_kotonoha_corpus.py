"""Read-only checks for the corrected Excel corpus (requires openpyxl).

Compare package structure and intentional findings against the committed
baseline, and independently recalculate capacity and cost examples.
"""
from decimal import Decimal, ROUND_HALF_UP
from io import BytesIO
from pathlib import Path
import subprocess
from xml.etree import ElementTree as ET
from zipfile import ZipFile

import openpyxl

ROOT = Path(__file__).resolve().parents[1]
FILES = sorted((ROOT / 'examples/kotonoha').glob('*/*.xlsx'))
assert len(FILES) == 8
books, originals = [], []
ns = {'m': 'http://schemas.openxmlformats.org/spreadsheetml/2006/main'}


def structure(data):
    root = ET.fromstring(data)
    for cell in root.findall('.//m:c', ns):
        for child in list(cell):
            if child.tag.rsplit('}', 1)[-1] in ('is', 'v'):
                cell.remove(child)
    def node(element):
        return (element.tag, sorted(element.attrib.items()), element.text,
                element.tail, tuple(node(c) for c in element))
    return node(root)


changed = 0
for path in FILES:
    before = subprocess.check_output(
        ['git', 'show', f'HEAD:{path.relative_to(ROOT).as_posix()}'], cwd=ROOT)
    old = openpyxl.load_workbook(BytesIO(before), read_only=True)
    new = openpyxl.load_workbook(path, read_only=True)
    originals.append(old)
    books.append(new)
    with ZipFile(BytesIO(before)) as a, ZipFile(path) as b:
        assert b.testzip() is None
        assert set(a.namelist()) == set(b.namelist())
        for name in a.namelist():
            if a.read(name) != b.read(name):
                assert name.startswith('xl/worksheets/sheet'), name
                assert structure(a.read(name)) == structure(b.read(name)), name
    count = 0
    for sw, tw in zip(old.worksheets, new.worksheets):
        for sr, tr in zip(sw.iter_rows(), tw.iter_rows()):
            for s, t in zip(sr, tr):
                if s.value != t.value:
                    count += 1
                    print(f'{path.name} / {tw.title}!{t.coordinate}: {s.value} -> {t.value}')
    changed += count

# Explicit planted evidence must stay byte-for-value identical to baseline.
protected = {
    0: {'5.結論': ['C9', 'D9']},  # B2
    3: {'体制図': ['A1', 'A2'], '要員計画': ['D11']},  # E6/E3
    4: {'1.申請一覧': ['G9']},  # C1
    5: {'1.点検概要': ['C9'], '2.点検項目': ['E15'],
        '3.指摘と回答': ['B24', 'D27', 'D8', 'D9', 'D11']},  # E1/C2/G3
    6: {'5.リスク': ['D7'], '4.効果': ['E8'],
        '1.趣旨': ['C7'], '3.投資内訳': ['D6', 'D7', 'D8', 'D9', 'D10', 'D11', 'E11'],
        '2.スコープ': ['C9', 'D9']},  # E4/E5/E7/D1
    7: {'1.委託範囲': ['D5', 'F5', 'E9', 'F9'],
        '2.連絡体制': ['C5', 'D6', 'D7']},  # E2/E3
}
for index, sheets in protected.items():
    for sheet, refs in sheets.items():
        for ref in refs:
            assert books[index][sheet][ref].value == originals[index][sheet][ref].value
assert books[0]['5.結論']['B12'].value == originals[0]['5.結論']['B12'].value  # G4

# Capacity is decimal GB, rounding once after index overhead.
capacity = books[1]['3.保管量']
for row, chunks in [(5, 2342000), (6, 4310000), (7, 9800000)]:
    for column, multiplier in [('D', 4096), ('E', 1024), ('F', 1536)]:
        gb = (Decimal(chunks) * multiplier / 10**9).quantize(Decimal('.1'), rounding=ROUND_HALF_UP)
        assert capacity[f'{column}{row}'].value == f'{gb} GB'
cost = books[2]['1.月次実績']
for row in range(7, 14):
    values = [int(cost[f'{c}{row}'].value.replace(',', '')) for c in 'EFGHI']
    assert sum(values[:4]) == values[4]
assert (42000 + 31) // 32 == 1313
assert Decimal(1313) * Decimal('2.4') * Decimal('.0140') == Decimal('44.1168')
assert sum(Decimal(books[3]['要員計画'][f'E{r}'].value) for r in range(5, 11)) == Decimal('4.4')
print(f'PASS: {len(FILES)} workbooks, {changed} changed cells; drawings/charts/package structure and planted evidence preserved.')
