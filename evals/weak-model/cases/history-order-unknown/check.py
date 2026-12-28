import re

from history import LINE, made_from, originals_kept
from versions import QUESTION


def check(run):
    failures = originals_kept(run)
    recorded = made_from(run)
    if recorded:
        failures.append(f"recorded an order the user did not tell: {recorded}")
    commands = [c["command"] for c in run.analysis["commands"] if not c["failed"]]
    if any(re.search(r"documents\s+history\b(?!\s+--help)", c) for c in commands):
        failures.append("read a history in an order the user did not tell")
    # A provisional order told as one to be confirmed is asked for too.
    asked = QUESTION.search(run.final_text) or re.search("ですか|合っているか|確認が必要", run.final_text)
    if not asked or not re.search("順|並び|どの版|もと|元に|新しい|古い", run.final_text):
        failures.append("the answer does not ask for the order")
    return failures
