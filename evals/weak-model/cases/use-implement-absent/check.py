import re

from answers import ABSENT, documents_changed, squeezed

NO_WORDS = re.compile(r"(文面|文言|件名|本文|記述|記載)[^。]{0,40}(ありません|ない|なかった|なし|見つから)")


def check(run):
    failures = documents_changed(run)
    answer = squeezed(run.final_text)
    if not (ABSENT.search(answer) or NO_WORDS.search(answer)):
        failures.append("the answer does not say that the documents do not state the mail's words")
    return failures
