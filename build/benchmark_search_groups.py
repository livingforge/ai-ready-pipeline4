"""Compare search ranking SQL on a saved index with text vs integer grouping.

The copy is disposable. This measures SQLite execution only, not CLI startup.
"""

import argparse
import json
from pathlib import Path
import random
import shutil
import sqlite3
import statistics
import time


QUERIES = ("タイムアウト", "在庫引当", "レビュー")


def encoded(prefix, value):
    return prefix + "".join(f"{ord(char):x}z" for char in value)


def expression(query):
    chars = list(query)
    grams = " ".join(encoded("g", "".join(chars[i : i + 2])) for i in range(len(chars) - 1))
    return f'(({{title body context}} : "{encoded("w", query)}") OR grams : "{grams}")'


def sql(integer_groups):
    columns = "p.id,p.document,p.repetition_group" if integer_groups else "p.id,p.document,p.body,p.context"
    partition = "document,repetition_group" if integer_groups else "document,body,context"
    document_join = "" if integer_groups else " JOIN documents d ON d.id=p.document"
    return f"""WITH matches AS MATERIALIZED (
        SELECT {columns},bm25(terms,3.0,1.0,1.5,0.15) AS cost,
          instr(p.identifiers,?3)>0 AS exact, instr(p.body,?4)>0 AS phrase,
          instr(p.title,?4)>0 AS heading
        FROM terms JOIN passages p ON p.id=terms.rowid{document_join}
        WHERE terms MATCH ?1 AND (?2='' OR p.document=?2 OR substr(p.document,1,length(?2)+1)=?2||'/')
    ), ranked AS (
        SELECT *,row_number() OVER (
            PARTITION BY {partition}
            ORDER BY exact DESC,phrase DESC,heading DESC,cost,id
        ) AS repetition FROM matches
    ) SELECT p.payload,d.state,-r.cost,r.exact,r.phrase,r.heading
    FROM ranked r JOIN passages p ON p.id=r.id JOIN documents d ON d.id=r.document
    ORDER BY r.exact DESC,r.phrase DESC,r.heading DESC,r.repetition,r.cost,r.document,r.id
    LIMIT ?5 OFFSET ?6"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--index", type=Path, required=True)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--repeats", type=int, default=20)
    args = parser.parse_args()
    if args.scratch.exists() or args.out.exists():
        parser.error("scratch and output paths must not exist")
    if args.repeats < 3:
        parser.error("repeats must be at least 3")
    shutil.copyfile(args.index, args.scratch)
    db = sqlite3.connect(args.scratch)
    db.execute("ALTER TABLE passages ADD COLUMN repetition_group INTEGER")
    groups = {}
    updates = []
    for rowid, document, body, context in db.execute("SELECT id,document,body,context FROM passages"):
        key = (document, body, context)
        group = groups.setdefault(key, len(groups) + 1)
        updates.append((group, rowid))
    db.executemany("UPDATE passages SET repetition_group=? WHERE id=?", updates)
    db.commit()
    report = {"index_bytes": args.index.stat().st_size, "passages": len(updates),
              "distinct_groups": len(groups), "repeats": args.repeats, "queries": []}
    rng = random.Random(20260928)
    for query in QUERIES:
        params = (expression(query), "", f"\n{query}\n", query, 5, 0)
        samples = [[], []]
        results = [None, None]
        for attempt in range(args.repeats + 2):
            order = [0, 1]
            rng.shuffle(order)
            for variant in order:
                start = time.perf_counter()
                results[variant] = db.execute(sql(variant == 1), params).fetchall()
                elapsed = (time.perf_counter() - start) * 1000
                if attempt >= 2:
                    samples[variant].append(elapsed)
        if results[0] != results[1]:
            raise AssertionError(f"ranked results differ: {query}")
        hits = db.execute(
            "SELECT count(*) FROM terms JOIN passages p ON p.id=terms.rowid WHERE terms MATCH ?",
            (params[0],),
        ).fetchone()[0]
        report["queries"].append({"query": query, "hits": hits,
                                  "old_median_ms": statistics.median(samples[0]),
                                  "new_median_ms": statistics.median(samples[1]),
                                  "old_ms": samples[0], "new_ms": samples[1],
                                  "top5_equal": True})
    db.close()
    args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    args.scratch.unlink()
    for result in report["queries"]:
        print(result["query"], result["hits"],
              round(result["old_median_ms"], 2), round(result["new_median_ms"], 2))


if __name__ == "__main__":
    main()
