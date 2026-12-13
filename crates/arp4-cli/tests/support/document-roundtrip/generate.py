"""Regenerate synthetic fixtures; pip install openpyxl python-docx python-pptx reportlab."""
from pathlib import Path

from docx import Document
from openpyxl import Workbook
from openpyxl.styles import Font, PatternFill
from pptx import Presentation
from pptx.util import Inches
from reportlab.pdfgen import canvas
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.cidfonts import UnicodeCIDFont


def main():
    root = Path(__file__).parent / "fixtures"
    root.mkdir(parents=True, exist_ok=True)
    book = Workbook()
    sheet = book.active
    sheet.title = "受注"
    sheet.append(["商品", "数量", "単価", "承認", "金額", "備考"])
    sheet.append(["原本の商品", 2, 1200.5, False, "=B2*C2", "変更前"])
    sheet.append(["保持する商品", 3, 500, True, "=B3*C3", "保持する備考"])
    sheet.merge_cells("A5:C5")
    sheet["A5"] = "結合見出し"
    sheet["C2"].number_format = '#,##0.00'
    for cell in sheet[1]:
        cell.font = Font(bold=True, color="FFFFFF")
        cell.fill = PatternFill("solid", fgColor="305080")
    sheet.freeze_panes = "B2"
    sheet.column_dimensions["A"].width = 24
    sheet.print_area = "A1:F5"
    book.create_sheet("保持")["A1"] = "別シートは変更しない"
    book.save(root / "order.xlsx")

    # Same synthetic business content in genuine documents, not renamed text files.
    doc = Document()
    doc.add_heading("Synthetic order", 0)
    doc.sections[0].header.paragraphs[0].text = "Header original"
    doc.sections[0].footer.paragraphs[0].text = "Footer unchanged"
    paragraph = doc.add_paragraph()
    paragraph.add_run("Styled original").bold = True
    paragraph.add_run(" / unchanged").italic = True
    table = doc.add_table(rows=0, cols=3)
    for values in [("Product", "Quantity", "Price"), ("Original product", "2", "1200.5")]:
        for cell, value in zip(table.add_row().cells, values):
            cell.text = value
    doc.save(root / "order.docx")
    slides = Presentation()
    slide = slides.slides.add_slide(slides.slide_layouts[5])
    slide.shapes.title.text = "Synthetic order"
    table = slide.shapes.add_table(2, 3, Inches(1), Inches(2), Inches(8), Inches(1)).table
    for r, values in enumerate([("Product", "Quantity", "Price"), ("Original product", "2", "1200.5")]):
        for c, value in enumerate(values):
            table.cell(r, c).text = value
    slide2 = slides.slides.add_slide(slides.slide_layouts[5])
    slide2.shapes.title.text = "Second slide unchanged"
    slides.save(root / "order.pptx")
    pdf = canvas.Canvas(str(root / "order.pdf"), invariant=1)
    pdf.drawString(72, 760, "Synthetic order")
    pdf.drawString(72, 730, "Product                 Quantity      Price")
    pdf.drawString(72, 710, "Original product        2             1200.5")
    pdf.showPage()
    pdf.drawString(72, 760, "Second page unchanged")
    pdf.save()
    pdfmetrics.registerFont(UnicodeCIDFont("HeiseiMin-W3"))
    pdf = canvas.Canvas(str(root / "order-ja.pdf"), invariant=1)
    pdf.setFont("HeiseiMin-W3", 12)
    pdf.drawString(72, 760, "原本の商品")
    pdf.drawString(72, 730, "保持する日本語")
    pdf.save()


if __name__ == "__main__":
    main()
