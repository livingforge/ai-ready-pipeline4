from history import LINE, originals_kept, record_is, told, used


def check(run):
    return (originals_kept(run)
            + record_is(run, {later: [earlier] for earlier, later in zip(LINE, LINE[1:])})
            + used(run, r"documents\s+history\b", "documents history")
            + told(run.final_text, [
                # An order taken from the names tells it as added in 2026年度10月
                # and changed from 12 to 10.
                ("added in YYY対応版", r"YYY対応版[^\n]{0,80}\n?[^\n]{0,40}追加|追加[^\n]{0,40}YYY対応版"),
                ("桁数 10 → 12 in 2026年度10月", "2026年度10月", r"10\D{1,12}12"),
                ("必須 in 性能改善", "性能改善", "任意", "必須"),
            ]))
