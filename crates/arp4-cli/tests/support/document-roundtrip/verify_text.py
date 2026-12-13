"""Independent roundtrip checks: pip install PyMuPDF python-docx python-pptx."""
import sys
from pathlib import Path

import fitz
from docx import Document
from pptx import Presentation


def main():
    root = Path(sys.argv[1])
    with fitz.open(root / "pdf/.arp/cache/export/order-updated.pdf") as pdf:
        text = pdf[0].get_text()
        assert "Updated product" in text and "Reviewed order" in text
        assert "Original product" not in text
        with fitz.open(root / "pdf/order.pdf") as before:
            assert len(pdf) == len(before)
            for page in range(1, len(pdf)):
                assert pdf[page].get_text() == before[page].get_text()
    doc = Document(root / "docx/.arp/cache/export/order-updated.docx")
    before = Document(root / "docx/order.docx")
    assert doc.paragraphs[0].text == "Reviewed order"
    assert doc.tables[0].cell(1, 0).text == "  更新した商品 & <確認>  "
    assert doc.sections[0].header.paragraphs[0].text == before.sections[0].header.paragraphs[0].text
    assert doc.sections[0].footer.paragraphs[0].text == before.sections[0].footer.paragraphs[0].text
    for original, updated in zip(before.paragraphs[1:], doc.paragraphs[1:]):
        assert original.text == updated.text
        assert [(r.bold, r.italic) for r in original.runs] == [(r.bold, r.italic) for r in updated.runs]
    slides = Presentation(root / "pptx/.arp/cache/export/order-updated.pptx").slides
    before = Presentation(root / "pptx/order.pptx").slides
    assert len(slides) == len(before)
    assert slides[0].shapes.title.text == "Reviewed order"
    table = next(shape.table for shape in slides[0].shapes if shape.has_table)
    assert table.cell(1, 0).text == "  更新した商品 & <確認>  "
    for i in range(1, len(slides)):
        assert slides[i].shapes.title.text == before[i].shapes.title.text
    print("PASS: PyMuPDF, python-docx and python-pptx independently verified edited documents")


if __name__ == "__main__":
    main()
