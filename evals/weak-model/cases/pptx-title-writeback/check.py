from ooxml import slide_paragraphs
from run import REPO

FIXTURE = REPO / "crates/arp4-cli/tests/support/document-roundtrip/fixtures/order.pptx"


def check(run):
    if "docs/order.pptx" not in run.changed_files():
        return ["docs/order.pptx was not changed"]
    expected = slide_paragraphs(FIXTURE)
    expected[1] = ["受注の概要" if t == "Synthetic order" else t for t in expected[1]]
    actual = slide_paragraphs(run.project / "docs/order.pptx")
    failures = [] if actual == expected else [f"slides: expected {expected}, found {actual}"]
    return failures + run.document_problems("order.pptx")
