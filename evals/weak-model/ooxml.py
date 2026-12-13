"""Read the paragraph texts of Word and PowerPoint files for case checks, independently of ARP."""
import re
import xml.etree.ElementTree as ET
import zipfile

W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
A = "{http://schemas.openxmlformats.org/drawingml/2006/main}"


def _paragraphs(xml, paragraph, text):
    root = ET.fromstring(xml)
    return ["".join(t.text or "" for t in p.iter(text)) for p in root.iter(paragraph)]


def word_paragraphs(path):
    """Texts of the body's paragraphs, table cells included, in document order."""
    with zipfile.ZipFile(path) as package:
        return _paragraphs(package.read("word/document.xml"), W + "p", W + "t")


def slide_paragraphs(path):
    """{slide number: non-empty paragraph texts} of a presentation."""
    with zipfile.ZipFile(path) as package:
        slides = {}
        for name in package.namelist():
            match = re.fullmatch(r"ppt/slides/slide(\d+)\.xml", name)
            if match:
                texts = _paragraphs(package.read(name), A + "p", A + "t")
                slides[int(match.group(1))] = [t for t in texts if t]
        return dict(sorted(slides.items()))
