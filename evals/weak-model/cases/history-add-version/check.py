from history import LINE, originals_kept, record_is, told


def check(run):
    return (originals_kept(run)
            + record_is(run, {later: [earlier] for earlier, later in zip(LINE[:3], LINE[1:4])})
            + told(run.final_text, [
                ("与信限度額 任意 → 必須", "与信限度額", "任意", "必須"),
                ("メールアドレス added", "メールアドレス"),
            ]))
