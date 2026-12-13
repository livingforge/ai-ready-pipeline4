"""Overwrite the names desktop Office stamps into the binary fixtures.

Saving in a binary format writes the Office user name (author, last saved by)
and the Windows account name (Excel's write-access record) of whoever ran
make_binary.ps1. Each is replaced in place by a fixed text of the same
length, so no offset in the file moves.

    python scrub_names.py "<Office user name>" "<Windows account name>"
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURES = ["order.doc", "order.ppt", "order.xls", "macro-sheet.xls"]


def neutral(length):
    return ("fixture" * (length // 7 + 1))[:length]


def main(names):
    for fixture in FIXTURES:
        path = HERE / fixture
        data = path.read_bytes()
        changed = 0
        for name in names:
            for encoding in ("cp932", "utf-16-le"):
                old = name.encode(encoding)
                new = neutral(len(name)).encode(encoding)
                if len(old) != len(new):  # a name not in single-byte letters
                    new = neutral(len(old)).encode("ascii") if encoding == "cp932" else new
                assert len(old) == len(new), (name, encoding)
                changed += data.count(old)
                data = data.replace(old, new)
        path.write_bytes(data)
        print(f"{fixture}: {changed} replaced")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    main(sys.argv[1:])
