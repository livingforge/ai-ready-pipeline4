"""Records of an adopted content page, keyed by the texts of their headings.

The content keys a table's records by the names of their columns (`A`, `B`)
and writes the headings once, in the table's `columns`: a map from column
names, or from the first and the last of a run of columns (`B:C`), to the
heading, or a list of such maps where there are several heading records. A
value under a heading stacked in its column is keyed `C(heading)`. The checks
ask for values by heading (`r["数量"]`), as a person reads the table.
"""

import re

import yaml

RESERVED = {"marks", "children", "fill_down", "blank_records"}


def number(column):
    """The number of a column name: A is 1, AA is 27."""
    n = 0
    for letter in column:
        n = n * 26 + ord(letter) - ord("A") + 1
    return n


def over(key, column):
    """Whether the heading keyed `key` (`B` or `B:C`) is over `column`."""
    first, _, last = key.partition(":")
    return number(first) <= number(column) <= number(last or first)


def heading(headings, column):
    """The text of the lowest heading over `column`, or the column's name."""
    for record in reversed(headings):
        for key, text in record.items():
            if over(key, column) and text not in (None, ""):
                return str(text)
    return column


def keyed(node, headings):
    """A record's values by the texts of their headings."""
    out = {}
    for key, value in node.items():
        if key in RESERVED:
            continue
        stacked = re.fullmatch(r"([A-Z]{1,3})\((.*)\)", key)
        out[stacked.group(2) if stacked else heading(headings, key)] = value
    return out


def nodes(rows, headings):
    for node in rows or []:
        if isinstance(node, dict):
            yield keyed(node, headings)
            yield from nodes(node.get("children"), headings)


def records(path):
    """Every record of every table of the content page at `path`."""
    page = yaml.safe_load(path.read_text(encoding="utf-8"))
    for element in page.get("elements", []):
        table = element.get("table") if isinstance(element, dict) else None
        if not table:
            continue
        columns = table.get("columns") or []
        headings = columns if isinstance(columns, list) else [columns]
        yield from nodes(table.get("rows"), headings)
