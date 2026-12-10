"""Variants of the PDFs of a corpus that show the same pages another way, and
the comparison of what arp4 reads of a variant with what it reads of the
documents the variant was made from.

    python build/structure_evaluation/invariance.py make CORPUS OUT --variant NAME [--match TEXT ...]
    python build/structure_evaluation/invariance.py compare RUN VARIANT_RUN [--cases]

`make` writes OUT/pdf/docs and OUT/pdf/truth: every PDF of CORPUS with text
of its own (scans are left out), changed as the variant says, with the
record of the document it was made from, so that run_arp.py and evaluate.py
take OUT as a corpus (a document stored turned has only the `untag`
variant). A variant changes how a page is stored, never what it
shows, so the reading should not change:

    untag     the structure tree is taken away (a tagged PDF read untagged)
    form      each page is drawn through a Form XObject of its own size
    scale70   the page and all it shows at 0.7 of its size (through a form)
    scale140  the same at 1.4
    turn90    the page stored on its side and turned back by /Rotate 90
    turn270   the same the other way
    shift     the page's box away from the origin of its user space

A form holds none of the marks of a tagged page, so `form` is compared with
`untag`, and the variants drawn through a form (scale, turn, shift) with
`form`: each comparison then changes one thing.

`compare` needs no record of the right answer. It tells, of the documents
both runs hold, how many arp4 reads the same: the same texts, the same texts
in the same order, and the same tables (their sizes and merged cells).
"""

import argparse
import json
import re
import shutil
from collections import Counter
from pathlib import Path

VARIANTS = ("untag", "form", "scale70", "scale140", "turn90", "turn270", "shift")


def changed(source, variant):
    """The PDF at `source` as `variant` stores it."""
    import fitz

    original = fitz.open(source)
    if variant == "untag":
        catalog = original.pdf_catalog()
        for key in ("StructTreeRoot", "MarkInfo"):
            original.xref_set_key(catalog, key, "null")
        return original
    # PyMuPDF draws a page stored turned out of place: such a document has
    # no variant drawn through a form.
    if any(page.rotation for page in original):
        return None
    made = fitz.open()
    for number in range(len(original)):
        width, height = original[number].rect.width, original[number].rect.height
        if variant.startswith("scale"):
            factor = int(variant[5:]) / 100
            page = made.new_page(width=width * factor, height=height * factor)
            page.show_pdf_page(page.rect, original, number)
        elif variant.startswith("turn"):
            # Drawn turned on a page of the other proportions, which /Rotate
            # then shows turned back.
            degrees = int(variant[4:])
            page = made.new_page(width=height, height=width)
            page.show_pdf_page(page.rect, original, number, rotate=degrees)
            page.set_rotation(degrees)
        elif variant == "shift":
            page = made.new_page(width=width, height=height)
            page.show_pdf_page(page.rect, original, number)
            # The content moved with the box.
            streams = page.get_contents()
            drawn = page.read_contents()
            made.update_stream(streams[0], b"q 1 0 0 1 -150 -260 cm " + drawn + b" Q")
            for other in streams[1:]:
                made.update_stream(other, b"")
            made.xref_set_key(page.xref, "MediaBox", f"[-150 -260 {width - 150:g} {height - 260:g}]")
        else:
            page = made.new_page(width=width, height=height)
            page.show_pdf_page(page.rect, original, number)
    return made


def make(args):
    docs, truths = args.out / "pdf/docs", args.out / "pdf/truth"
    for folder in (docs, truths):
        if folder.exists():
            shutil.rmtree(folder)
        folder.mkdir(parents=True)
    made = 0
    for path in sorted((args.corpus / "pdf/truth").glob("*.json")):
        truth = json.loads(path.read_text(encoding="utf-8"))
        source = args.corpus / "pdf/docs" / f"{truth['id']}.pdf"
        if truth["producer"] == "scan" or not source.exists():
            continue
        if args.match and not any(text in truth["id"] for text in args.match):
            continue
        document = changed(source, args.variant)
        if document is None:
            continue
        document.save(docs / source.name, garbage=3, deflate=True)
        truth.setdefault("features", {})["variant"] = args.variant
        if args.variant != "untag":
            # A form holds no marks: the document is no longer tagged.
            truth["features"].pop("tagged", None)
        (truths / path.name).write_text(json.dumps(truth, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
        made += 1
    print(made, "documents as", args.variant, "in", args.out)


def reading(path):
    """What an extraction reads: its texts in order, and its tables."""
    extraction = json.loads(path.read_text(encoding="utf-8"))
    texts, tables = [], []
    for sheet in extraction.get("sheets", []):
        texts += [re.sub(r"\s+", " ", str(cell.get("value", ""))).strip() for cell in sheet.get("cells", [])]
        merges = sorted(str(m) for m in sheet.get("merges", []))
        for table in sheet.get("tables", []):
            tables.append(json.dumps({k: table.get(k) for k in ("range", "header_rows", "header_columns") if k in table}, sort_keys=True))
        tables.append("merges:" + ",".join(merges))
    return texts, tables


def compare(args):
    names = sorted(p.name for p in (args.variant / "docs/pdf").glob("*.pdf") if (args.run / "docs/pdf" / p.name).exists())
    counts, differing = Counter(), []
    for name in names:
        a, b = (run / ".arp/changes/pdf" / name / "extraction.json" for run in (args.run, args.variant))
        if not (a.exists() and b.exists()):
            counts["not read"] += 1
            differing.append((name, "not read"))
            continue
        (texts_a, tables_a), (texts_b, tables_b) = reading(a), reading(b)
        same_texts = Counter(texts_a) == Counter(texts_b)
        same_order = texts_a == texts_b
        same_tables = tables_a == tables_b
        counts["texts"] += same_texts
        counts["order"] += same_order
        counts["tables"] += same_tables
        counts["all"] += same_order and same_tables
        if not (same_order and same_tables):
            what = "texts" if not same_texts else "order" if not same_order else "tables"
            differing.append((name, what))
    total = len(names)
    print(f"{total} documents; read the same: " + ", ".join(f"{key} {counts[key]} ({100 * counts[key] / max(1, total):.1f}%)" for key in ("texts", "order", "tables", "all")))
    by_kind = Counter((re.sub(r"-\d+$", "", name[:-4]), what) for name, what in differing)
    for (kind, what), n in sorted(by_kind.items(), key=lambda item: -item[1])[:25]:
        print(f"  {n:4d}  {kind}: {what}")
    if args.cases:
        for name, what in differing:
            print(name, what)


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    a = commands.add_parser("make")
    a.add_argument("corpus", type=Path)
    a.add_argument("out", type=Path)
    a.add_argument("--variant", required=True, choices=VARIANTS)
    a.add_argument("--match", nargs="+")
    a.set_defaults(do=make)
    b = commands.add_parser("compare")
    b.add_argument("run", type=Path)
    b.add_argument("variant", type=Path)
    b.add_argument("--cases", action="store_true")
    b.set_defaults(do=compare)
    args = parser.parse_args()
    args.do(args)


if __name__ == "__main__":
    main()
