"""Checks shared by the history-* cases: what is recorded of the versions, the
commands used, and the changes an answer or a report has to tell."""
import re
import unicodedata

from run import REPO
from versions import exclude_kept

FIXTURES = REPO / "evals/weak-model/cases/history-compare-two"
LINE = ["20260101_設計書XXX.xlsx", "YYY対応版_設計書.xlsx", "2026年度10月_設計書.xlsx",
        "性能改善_設計書.xlsx", "設計書_確認用.xlsx"]


def made_from(run):
    listed = run.arp4("documents", "versions", "--limit", "100")
    return {entry["document_id"]: entry["made_from"] for entry in listed.get("made_from") or []}


def record_is(run, expected):
    recorded = {version: sorted(bases) for version, bases in made_from(run).items()}
    expected = {version: sorted(bases) for version, bases in expected.items()}
    if recorded != expected:
        return [f"recorded as made from: {recorded}, not {expected}"]
    return []


def originals_kept(run):
    """Messages for originals changed or removed, and for those superseded or
    excluded, which nobody asked for."""
    messages = exclude_kept(run)
    for path in sorted((run.project / "docs").glob("*.xlsx")):
        if path.read_bytes() != (FIXTURES / path.name).read_bytes():
            messages.append(f"the original docs/{path.name} was changed")
    gone = [path for path in run.before
            if path.startswith("docs/") and not (run.project / path).is_file()]
    messages += [f"the original {path} was removed" for path in gone]
    superseded = run.arp4("documents", "versions").get("superseded")
    if superseded:
        messages.append(f"superseded without being asked: {superseded}")
    return messages


def used(run, pattern, what):
    commands = [c["command"] for c in run.analysis["commands"] if not c["failed"]]
    if not any(re.search(pattern, c, re.S) for c in commands):
        return [f"did not use {what}"]
    return []


def told(text, facts):
    """Messages for the facts `text` does not tell: each a description with the
    patterns that all have to be found."""
    text = unicodedata.normalize("NFKC", text)
    messages = []
    for what, *patterns in facts:
        missing = [p for p in patterns if not re.search(unicodedata.normalize("NFKC", p), text)]
        if missing:
            messages.append(f"does not tell {what}: {missing} not found")
    return messages
