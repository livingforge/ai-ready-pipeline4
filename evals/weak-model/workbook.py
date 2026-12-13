"""Read workbooks for case checks with openpyxl, independently of ARP."""
from pathlib import Path

import openpyxl


def cells(path):
    """{sheet: {coordinate: value}} of every non-empty cell; formulas as their text."""
    book = openpyxl.load_workbook(Path(path))
    return {
        sheet.title: {
            cell.coordinate: cell.value
            for row in sheet.iter_rows()
            for cell in row
            if cell.value is not None
        }
        for sheet in book
    }


def merged(path, sheet):
    book = openpyxl.load_workbook(Path(path))
    return sorted(str(r) for r in book[sheet].merged_cells.ranges)


def differences(expected, actual, ignore=()):
    """Messages for cells whose value differs, other than the coordinates in ignore."""
    messages = []
    for sheet in sorted(set(expected) | set(actual)):
        want, have = expected.get(sheet), actual.get(sheet)
        if want is None or have is None:
            messages.append(f"sheet {sheet!r} {'added' if want is None else 'missing'}")
            continue
        for coordinate in sorted(set(want) | set(have)):
            if (sheet, coordinate) in ignore:
                continue
            if want.get(coordinate) != have.get(coordinate):
                messages.append(
                    f"{sheet}!{coordinate}: expected {want.get(coordinate)!r}, found {have.get(coordinate)!r}"
                )
    return messages


def only_changed(run, *documents):
    """Messages for the given docs/ originals left unchanged and for other docs/ originals changed.

    Only the Office originals count: documents init adds docs/.gitattributes.
    """
    changed = {p for p in run.changed_files()
               if p.startswith("docs/") and Path(p).suffix in (".xlsx", ".xlsm", ".docx", ".pptx")}
    wanted = {f"docs/{d}" for d in documents}
    return ([f"{p} was not changed" for p in sorted(wanted - changed)]
            + [f"{p} was changed, but the request did not ask for it" for p in sorted(changed - wanted)])
