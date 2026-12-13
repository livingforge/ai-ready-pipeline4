"""Check that an edited form-style workbook (方眼紙の設計書) keeps its form, independently of ARP.

A design document is laid out with merged cells, borders, fills and fonts; a value can be
right while the form around it is broken. These helpers compare the edited workbook with
the original cell by cell, with the rows the agent inserted taken out, and compare each
inserted row with the original row it should look like.
"""
from pathlib import Path

import openpyxl
from openpyxl.utils import get_column_letter, range_boundaries


def _color(color):
    if color is None:
        return None
    if color.type == "rgb":
        return ("rgb", color.rgb)
    if color.type == "theme":
        return ("theme", color.theme, round(color.tint or 0, 3))
    if color.type == "indexed":
        return ("indexed", color.indexed)
    return (color.type,)


def _side(side):
    return (side.style, _color(side.color)) if side is not None and side.style else None


WEIGHT = {None: 0, "hair": 1, "dotted": 1, "dashDotDot": 1, "dashDot": 1, "dashed": 1, "thin": 2,
          "mediumDashDotDot": 3, "slantDashDot": 3, "mediumDashDot": 3, "mediumDashed": 3,
          "medium": 4, "double": 5, "thick": 6}


def _edge(own, neighbour):
    """The line drawn on an edge that a cell and its neighbour may both store: the heavier."""
    sides = [s for s in (own, neighbour) if s is not None]
    return max(sides, key=lambda s: WEIGHT.get(s[0], 2)) if sides else None


def edges(sheet, row, column):
    """The lines drawn around a cell (left, right, top, bottom, diagonals), as a reader sees them.

    Excel draws the line between two cells from either cell's border, so the same sheet can
    store it on one side or the other; this compares what is drawn.
    """
    border = sheet.cell(row, column).border

    def side(r, c, name):
        if r < 1 or c < 1:
            return None
        return _side(getattr(sheet.cell(r, c).border, name))

    return (
        _edge(_side(border.left), side(row, column - 1, "right")),
        _edge(_side(border.right), side(row, column + 1, "left")),
        _edge(_side(border.top), side(row - 1, column, "bottom")),
        _edge(_side(border.bottom), side(row + 1, column, "top")),
        _side(border.diagonal) if border.diagonalUp or border.diagonalDown else None,
        bool(border.diagonalUp),
        bool(border.diagonalDown),
    )


def style(cell):
    """What a reader sees of a cell other than its value."""
    font, fill, alignment = cell.font, cell.fill, cell.alignment
    return {
        "font": (font.name, font.sz, bool(font.b), bool(font.i), font.u, bool(font.strike), _color(font.color)),
        "fill": (fill.fill_type, _color(fill.fgColor)) if fill is not None and fill.fill_type else None,
        "border": edges(cell.parent, cell.row, cell.column),
        "alignment": (
            alignment.horizontal,
            alignment.vertical,
            bool(alignment.wrap_text),
            bool(alignment.shrink_to_fit),
            alignment.indent,
            alignment.text_rotation,
        ),
        "number_format": cell.number_format,
    }


class Rows:
    """Maps the original's row numbers to the edited sheet's after rows were inserted and deleted.

    inserted is a list of (after, count): count rows were inserted below original row after.
    deleted is a list of (first, count): original rows first to first + count - 1 were deleted.
    """

    def __init__(self, inserted=(), deleted=()):
        self.inserted = sorted(inserted)
        self.deleted = {first + i for first, count in deleted for i in range(count)}

    def new(self, row):
        """The edited sheet's row for original row; None for a deleted row."""
        if row in self.deleted:
            return None
        return (row + sum(count for after, count in self.inserted if after < row)
                - sum(1 for d in self.deleted if d < row))

    def nearest(self, row):
        """The edited row of row, or of the first row below it that was not deleted."""
        while row in self.deleted:
            row += 1
        return self.new(row)

    def is_inserted(self, new_row):
        return not any(self.new(r) == new_row for r in range(1, new_row + len(self.deleted) + 1))


def _shift_rows_in(text, rows):
    """A range reference such as 'S'!$A$1:$AN$60 with its row numbers mapped through rows."""
    import re

    if text is None:
        return None
    return re.sub(r"(\$?[A-Z]{1,3}\$?)(\d+)", lambda m: m.group(1) + str(rows.nearest(int(m.group(2)))), text)


def _sheet_properties(sheet, rows):
    setup = sheet.page_setup
    return {
        "print_area": _shift_rows_in(sheet.print_area, rows),
        "print_titles": (sheet.print_title_rows, sheet.print_title_cols),
        "orientation": setup.orientation,
        "paper_size": setup.paperSize,
        "fit_to": (setup.fitToWidth, setup.fitToHeight, sheet.sheet_properties.pageSetUpPr.fitToPage
                   if sheet.sheet_properties.pageSetUpPr is not None else None),
        "scale": setup.scale,
        "row_breaks": sorted(rows.nearest(b.id) for b in sheet.row_breaks.brk),
        "column_breaks": sorted(b.id for b in sheet.col_breaks.brk),
        "gridlines": sheet.sheet_view.showGridLines,
        "column_widths": {
            key: dimension.width for key, dimension in sheet.column_dimensions.items() if dimension.width
        },
        "state": sheet.sheet_state,
    }


def _shift_range(text, rows):
    """The range's place in the edited sheet; None when all of its rows were deleted."""
    min_col, min_row, max_col, max_row = range_boundaries(text)
    kept_rows = [rows.new(r) for r in range(min_row, max_row + 1) if rows.new(r) is not None]
    if not kept_rows:
        return None
    # A merge that spans inserted rows grows with them, and shrinks by its deleted rows.
    return f"{get_column_letter(min_col)}{kept_rows[0]}:{get_column_letter(max_col)}{kept_rows[-1]}"


def kept(original, edited, inserted=None, changed=(), restyled=(), deleted=None):
    """Messages for everything of the original that the edited workbook no longer has.

    inserted: {sheet: [(after, count), ...]} rows the edit was meant to insert.
    deleted: {sheet: [(first, count), ...]} original rows the edit was meant to delete.
    changed: {(sheet, original coordinate)} cells whose value the edit was meant to change;
    their style must still be kept.
    restyled: {(sheet, original row)} rows whose style the edit may change, such as the last
    row of a table whose bottom edge moves to a row added below it; compare them with like_row.
    Inserted rows themselves are not compared here; use like_row for them.
    """
    inserted = inserted or {}
    deleted = deleted or {}
    changed = set(changed)
    restyled = set(restyled)
    before = openpyxl.load_workbook(Path(original))
    after = openpyxl.load_workbook(Path(edited))
    messages = []
    if before.sheetnames != after.sheetnames:
        messages.append(f"sheets changed from {before.sheetnames} to {after.sheetnames}")
    for name in before.sheetnames:
        if name not in after.sheetnames:
            continue
        old, new = before[name], after[name]
        rows = Rows(inserted.get(name, ()), deleted.get(name, ()))
        want, have = _sheet_properties(old, rows), _sheet_properties(new, Rows())
        for key in want:
            if want[key] != have[key]:
                messages.append(f"{name}: {key} changed from {want[key]!r} to {have[key]!r}")
        want_merges = {_shift_range(str(r), rows) for r in old.merged_cells.ranges} - {None}
        have_merges = {str(r) for r in new.merged_cells.ranges}
        new_rows_merges = {
            m for m in have_merges - want_merges
            if all(rows.is_inserted(r) for r in range(range_boundaries(m)[1], range_boundaries(m)[3] + 1))
        }
        for merge in sorted(want_merges - have_merges):
            messages.append(f"{name}: merge {merge} lost")
        for merge in sorted(have_merges - want_merges - new_rows_merges):
            messages.append(f"{name}: merge {merge} added outside the inserted rows")
        for row in range(1, old.max_row + 1):
            if rows.new(row) is None:
                continue
            height_old = old.row_dimensions[row].height
            height_new = new.row_dimensions[rows.new(row)].height
            if height_old != height_new:
                messages.append(f"{name}: row {row} height {height_old} became {height_new}")
            for column in range(1, max(old.max_column, new.max_column) + 1):
                cell_old = old.cell(row, column)
                cell_new = new.cell(rows.new(row), column)
                where = f"{name}!{cell_old.coordinate}"
                if cell_new.coordinate != cell_old.coordinate:
                    where += f" (now {cell_new.coordinate})"
                if (name, cell_old.coordinate) not in changed and cell_old.value != cell_new.value:
                    messages.append(f"{where}: value {cell_old.value!r} became {cell_new.value!r}")
                comment_old = cell_old.comment.text if cell_old.comment else None
                comment_new = cell_new.comment.text if cell_new.comment else None
                if comment_old != comment_new:
                    messages.append(f"{where}: comment {comment_old!r} became {comment_new!r}")
                if (name, row) in restyled:
                    continue
                style_old, style_new = style(cell_old), style(cell_new)
                for key in style_old:
                    if style_old[key] != style_new[key]:
                        messages.append(f"{where}: {key} {style_old[key]!r} became {style_new[key]!r}")
        if len(old.conditional_formatting) != len(new.conditional_formatting):
            messages.append(f"{name}: conditional formats changed")
        if len(old.data_validations.dataValidation) != len(new.data_validations.dataValidation):
            messages.append(f"{name}: data validations changed")
        if len(old._images) != len(new._images) or len(old._charts) != len(new._charts):
            messages.append(f"{name}: pictures or charts changed")
    if set(before.defined_names) != set(after.defined_names):
        messages.append("defined names changed")
    return messages[:40] + ([f"... and {len(messages) - 40} more"] if len(messages) > 40 else [])


def like_row(original, edited, sheet, new_row, model_row, columns=None, ignore=("fill",)):
    """Messages where inserted row new_row of the edited sheet does not look like model_row of the original.

    Compares the merges that lie in the row, and each cell's border, font, alignment and
    number format (fill is ignored by default: striped forms alternate it). columns limits
    the comparison to a range of column numbers.
    """
    old = openpyxl.load_workbook(Path(original))[sheet]
    new = openpyxl.load_workbook(Path(edited))[sheet]
    messages = []

    def row_merges(ws, row):
        result = set()
        for r in ws.merged_cells.ranges:
            if r.min_row == r.max_row == row:
                result.add(f"{get_column_letter(r.min_col)}:{get_column_letter(r.max_col)}")
        return result

    want, have = row_merges(old, model_row), row_merges(new, new_row)
    if columns:
        first, last = columns
        keep = lambda m: first <= range_boundaries(m.split(":")[0] + "1")[0] <= last
        want, have = {m for m in want if keep(m)}, {m for m in have if keep(m)}
    for merge in sorted(want - have):
        messages.append(f"{sheet} row {new_row}: merge {merge} missing (row {model_row} has it)")
    for merge in sorted(have - want):
        messages.append(f"{sheet} row {new_row}: merge {merge} that row {model_row} does not have")
    first, last = columns or (1, old.max_column)
    for column in range(first, last + 1):
        style_old = style(old.cell(model_row, column))
        style_new = style(new.cell(new_row, column))
        for key in style_old:
            if key in ignore:
                continue
            if style_old[key] != style_new[key]:
                letter = get_column_letter(column)
                messages.append(
                    f"{sheet}!{letter}{new_row}: {key} {style_new[key]!r}, row {model_row} has {style_old[key]!r}"
                )
    return messages[:20] + ([f"... and {len(messages) - 20} more"] if len(messages) > 20 else [])


XDR = "{http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing}"
DML = "{http://schemas.openxmlformats.org/drawingml/2006/main}"
REL = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"
PKG = "{http://schemas.openxmlformats.org/package/2006/relationships}"
SML = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"


def _drawing_part(package, sheet):
    """Path of the drawing part of the named sheet in the package, or None."""
    import posixpath
    import xml.etree.ElementTree as ET

    workbook = ET.fromstring(package.read("xl/workbook.xml"))
    rels = ET.fromstring(package.read("xl/_rels/workbook.xml.rels"))
    targets = {r.get("Id"): r.get("Target") for r in rels.iter(PKG + "Relationship")}
    for element in workbook.iter(SML + "sheet"):
        if element.get("name") != sheet:
            continue
        target = targets[element.get(REL + "id")].lstrip("/")
        sheet_path = target if target.startswith("xl/") else "xl/" + target
        sheet_rels = posixpath.join(posixpath.dirname(sheet_path), "_rels", posixpath.basename(sheet_path) + ".rels")
        if sheet_rels not in package.namelist():
            return None
        for r in ET.fromstring(package.read(sheet_rels)).iter(PKG + "Relationship"):
            if r.get("Type").endswith("/drawing"):
                return posixpath.normpath(posixpath.join(posixpath.dirname(sheet_path), r.get("Target")))
    return None


def drawings(path, sheet):
    """{shape name: what a reader sees of it} for the shapes, pictures and connectors of a sheet.

    The position is the cell anchor (0-based rows and columns with offsets); the shape's own
    geometry, line, fill and text formatting are kept as XML text without the xfrm offset,
    which Excel recomputes from the anchor.
    """
    import xml.etree.ElementTree as ET
    import zipfile

    result = {}
    with zipfile.ZipFile(Path(path)) as package:
        part = _drawing_part(package, sheet)
        if part is None:
            return result
        root = ET.fromstring(package.read(part))
        for anchor in root:
            kind = anchor.tag.replace(XDR, "")

            def mark(name):
                m = anchor.find(XDR + name)
                if m is None:
                    return None
                return tuple(int(m.find(XDR + k).text) for k in ("col", "colOff", "row", "rowOff"))

            ext = anchor.find(XDR + "ext")
            for item in anchor:
                if item.tag in (XDR + "from", XDR + "to", XDR + "ext", XDR + "pos", XDR + "clientData"):
                    continue
                properties = item.find(f".//{XDR}cNvPr")
                name = properties.get("name") if properties is not None else item.tag
                text = "\n".join(
                    "".join(t.text or "" for t in p.iter(DML + "t")) for p in item.iter(DML + "p")
                )
                connections = tuple(
                    (c.tag.replace(DML, ""), c.get("id"), c.get("idx"))
                    for c in item.iter() if c.tag in (DML + "stCxn", DML + "endCxn")
                )
                ids = {}
                for shape in root.iter():
                    p = shape.find(f"./*/{XDR}cNvPr") if shape.tag in (XDR + "sp", XDR + "cxnSp", XDR + "pic") else None
                    if p is not None:
                        ids[p.get("id")] = p.get("name")
                look = []
                for element in item.iter():
                    if element.tag in (DML + "off", DML + "t"):
                        continue
                    attributes = dict(element.attrib)
                    if element.tag == DML + "ext" and element.get("uri") is None:
                        attributes = {"cx": element.get("cx"), "cy": element.get("cy")}
                    look.append((element.tag.split("}")[-1], tuple(sorted(attributes.items()))))
                result[name] = {
                    "anchor": kind,
                    "edit_as": anchor.get("editAs"),
                    "from": mark("from"),
                    "to": mark("to"),
                    "ext": (ext.get("cx"), ext.get("cy")) if ext is not None else None,
                    "text": text,
                    "connections": tuple((end, ids.get(i), idx) for end, i, idx in connections),
                    "look": tuple(look),
                }
    return result


def drawings_kept(original, edited, sheet, inserted=(), changed_text=None, deleted=(), removed=()):
    """Messages where the shapes of a sheet differ from the original's beyond the intended edits.

    inserted: [(after, count)] rows inserted in the sheet; anchors below them must move down
    by as many rows (a shape spanning the inserted rows grows with them, as in Excel).
    deleted: [(first, count)] original rows deleted; anchors below them move up.
    changed_text: {shape name: new text} shapes whose text the edit was meant to change.
    removed: names of the shapes the edit was meant to delete.
    """
    changed_text = changed_text or {}
    rows = Rows(inserted, deleted)
    before, after = drawings(original, sheet), drawings(edited, sheet)
    messages = []
    for name in sorted(set(removed) & set(after)):
        messages.append(f"{sheet}: shape {name!r} should have been deleted")
    before = {k: v for k, v in before.items() if k not in set(removed)}
    for name in sorted(set(before) - set(after)):
        messages.append(f"{sheet}: shape {name!r} lost")
    for name in sorted(set(after) - set(before)):
        messages.append(f"{sheet}: shape {name!r} added")
    for name in sorted(set(before) & set(after)):
        old, new = before[name], after[name]
        for key in ("from", "to"):
            if old[key] is None:
                continue
            col, col_off, row, row_off = old[key]
            want = (col, col_off, rows.nearest(row + 1) - 1, row_off)
            if new[key] != want:
                messages.append(f"{sheet}: shape {name!r} {key} {new[key]}, expected {want} (column, offset, row, offset)")
        for key in ("anchor", "edit_as", "ext", "connections", "look"):
            if old[key] != new[key]:
                detail = "" if key == "look" else f" {old[key]!r} became {new[key]!r}"
                messages.append(f"{sheet}: shape {name!r} {key} changed{detail}")
        want_text = changed_text.get(name, old["text"])
        if new["text"] != want_text:
            messages.append(f"{sheet}: shape {name!r} text {new['text']!r}, expected {want_text!r}")
    return messages


def fill_of(path, sheet, coordinate):
    return style(openpyxl.load_workbook(Path(path))[sheet][coordinate])["fill"]
