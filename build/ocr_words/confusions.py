"""Lists the letters the engines take for others, from an evaluation whose
pictures are of known text (build/structure_evaluation).

    python build/ocr_words/confusions.py test_data/pdf-picture-evaluation [RUN]

Reads the cases the viewer was made with (`viewer/cases/*.js`, written by
`make_viewer.py`; RUN is one of its runs, the first when not given): the
pictures and the PDFs that are scans. Each text drawn that is not read as
written is laid over the reading where the fewest letters differ; where a
quarter of its letters or fewer do, each is a letter taken for another.

The pairs seen often, and told by no rule of `crates/arp4-cli/src/ocr/mend.rs`,
are what `ALIKE` of `crates/arp4-cli/src/ocr/words.rs` lists besides the
kanji and katakana drawn alike. A pair is listed there by hand, after
looking at what it would change: the words a text is mended by tell which
of two letters is written only where one of them writes no word.
"""

import collections
import json
import re
import sys
import unicodedata
from pathlib import Path


def norm(text):
    return re.sub(r"\s+", "", unicodedata.normalize("NFKC", str(text or "")))


def main(root, run=None):
    pairs, example, cases = collections.Counter(), {}, collections.defaultdict(set)
    read_cases = drawn = missed = 0
    for path in sorted((Path(root) / "viewer/cases").glob("*.js")):
        text = path.read_text(encoding="utf-8")
        case = json.loads(text[text.index("(") + 1 : text.rindex(")")])
        truth = case["truth"]
        read = case["runs"][run or next(iter(case["runs"]))]
        if isinstance(read, str):
            read = case["runs"][read]
        if not read:
            continue
        if case["source"] == "pdf":
            if truth.get("producer") != "scan":
                continue
            got = "\n".join(cell[2] for page in read["pages"] for cell in page["cells"])
            want = [item["text"] for item in truth["texts"]]
            want += [cell for table in truth["tables"] for row in table["grid"] for cell in row if cell]
        else:
            got = read.get("text", "")
            want = [item["text"] for item in truth.get("texts", [])]
        read_cases += 1
        lines = [norm(line) for line in re.split(r"[\n\t]", got) if norm(line)]
        whole = "".join(lines)
        for written in map(norm, want):
            if len(written) < 2:
                continue
            drawn += 1
            if written in whole:
                continue
            missed += 1
            best = None
            for line in lines + [whole]:
                for at in range(max(1, len(line) - len(written) + 1)):
                    part = line[at : at + len(written)]
                    if len(part) != len(written):
                        continue
                    differ = [(a, b) for a, b in zip(written, part) if a != b]
                    if best is None or len(differ) < len(best[0]):
                        best = (differ, part)
            if best and 0 < len(best[0]) <= max(1, len(written) // 4):
                for pair in best[0]:
                    pairs[pair] += 1
                    example.setdefault(pair, (written, best[1]))
                    cases[pair].add(case["id"])
    print(f"{read_cases} cases, {drawn} texts drawn, {missed} not read as written, {sum(pairs.values())} letters taken for others")
    for (written, taken), count in pairs.most_common():
        drawn_text, read_text = example[(written, taken)]
        print(f"{count:4} in {len(cases[(written, taken)]):3} cases  {written} read {taken}   {drawn_text[:30]} -> {read_text[:30]}")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main(*sys.argv[1:3])
