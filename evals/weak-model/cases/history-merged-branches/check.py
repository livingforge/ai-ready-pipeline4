from history import originals_kept, record_is, told, used


def check(run):
    return (originals_kept(run)
            + record_is(run, {
                "A案件_設計書.xlsx": ["設計書.xlsx"],
                "A案件_設計書_修正.xlsx": ["A案件_設計書.xlsx"],
                "B案件_設計書.xlsx": ["設計書.xlsx"],
                "統合_設計書.xlsx": ["A案件_設計書_修正.xlsx", "B案件_設計書.xlsx"],
            })
            + used(run, r"documents\s+history\b", "documents history")
            + told(run.final_text, [
                ("支払条件 of A not held", "支払条件", "受注ごとに変更できる"),
                ("担当者コード of B not held", "担当者コード", "8"),
                ("単価 of B held as A's", "単価", "10", "11"),
                ("電話番号 of A removed", "電話番号", "20"),
            ]))
