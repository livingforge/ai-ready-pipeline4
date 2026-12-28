from history import originals_kept, told, used


def check(run):
    return (originals_kept(run)
            + used(run, r"documents\s+compare\b.*--base", "documents compare --base")
            + told(run.final_text, [
                ("単価 桁数 11 against 10", "単価", r"(?<!\d)11(?!\d)", r"(?<!\d)10(?!\d)"),
                ("電話番号 桁数 20 against its removal", "電話番号", "20", "削除|消"),
            ]))
