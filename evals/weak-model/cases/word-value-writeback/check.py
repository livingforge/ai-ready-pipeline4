from ooxml import word_paragraphs
from run import REPO

FIXTURE = REPO / "crates/arp4-cli/tests/support/document-roundtrip/fixtures/order.docx"


def check(run):
    if "docs/order.docx" not in run.changed_files():
        return ["docs/order.docx was not changed"]
    expected = ["1500" if t == "1200.5" else t for t in word_paragraphs(FIXTURE)]
    actual = word_paragraphs(run.project / "docs/order.docx")
    failures = [] if actual == expected else [f"paragraphs: expected {expected}, found {actual}"]
    return failures + run.document_problems("order.docx")
