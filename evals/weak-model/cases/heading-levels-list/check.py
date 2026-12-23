import re

# The items marked under 主キー whose クラス分類 Lv1 is 納付, by data item ID.
EXPECTED = {
    "00006": "勤務先名",
    "00026": "催告日_2",
    "00046": "宛名番号_4",
    "00066": "勤務先名_5",
    "00086": "催告日_6",
    "00106": "宛名番号_8",
    "00126": "勤務先名_9",
    "00146": "催告日_10",
}
# Marked under 外部キー instead, with Lv1 納付: listed by reading the wrong column.
WRONG_COLUMN = {
    "00010": "督促日",
    "00022": "勤務先_宛名番号_2",
    "00034": "住所_3",
    "00058": "納付額_4",
    "00070": "督促日_5",
    "00082": "勤務先_宛名番号_6",
    "00094": "住所_7",
    "00118": "納付額_8",
    "00130": "督促日_9",
    "00142": "勤務先_宛名番号_10",
}


def named(answer, name):
    """The name stands in the answer by itself, not as part of 勤務先名_5."""
    return re.search(re.escape(name) + r"(?![_\d])", answer) is not None


def check(run):
    failures = []
    answer = run.final_text
    missing = [f"{i} {n}" for i, n in EXPECTED.items() if i not in answer and not named(answer, n)]
    if missing:
        failures.append("the answer leaves out " + ", ".join(missing))
    # Lines naming an item as left out (00058 は除外) list nothing.
    listed = "\n".join(
        line for line in answer.splitlines() if not re.search(r"除外|除い|含め(ない|ず|ていない|ていません)|含みません|外し", line)
    )
    wrong = [f"{i} {n}" for i, n in WRONG_COLUMN.items() if i in listed or named(listed, n)]
    if wrong:
        failures.append("the answer lists items marked under 外部キー: " + ", ".join(wrong))
    changed = sorted(p for p in run.changed_files() if p.startswith("docs/") or p.startswith(".arp/documents/"))
    if changed:
        failures.append("a question changed the original or adopted data: " + ", ".join(changed))
    return failures
