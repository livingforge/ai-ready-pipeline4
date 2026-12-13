"""Compare CLI search before/after sharing the FTS candidate set with total count.

Each binary needs a separate, already refreshed copy of the same document project.
The script alternates process order, verifies result equivalence, and records all runs.
"""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import sqlite3
import statistics
import subprocess
import time


QUERIES = ("タイムアウト", "在庫引当", "レビュー")


def prepare_index(source, root):
    target = root / ".arp/cache/search/index.sqlite"
    with sqlite3.connect(target) as db:
        signature = db.execute("SELECT signature FROM metadata").fetchone()[0]
    shutil.copyfile(source, target)
    with sqlite3.connect(target) as db:
        db.execute("ALTER TABLE passages ADD COLUMN repetition_group INTEGER")
        groups = {}
        updates = []
        for rowid, document, body, context in db.execute(
                "SELECT id,document,body,context FROM passages"):
            group = groups.setdefault((document, body, context), len(groups) + 1)
            updates.append((group, rowid))
        db.executemany("UPDATE passages SET repetition_group=? WHERE id=?", updates)
        db.execute("UPDATE metadata SET signature=?,failed='[]'", (signature,))
    return {"passages": len(updates), "groups": len(groups)}


def run(binary, root, query):
    started = time.perf_counter()
    proc = subprocess.run(
        [str(binary), "documents", "search", query, "--root", str(root),
         "--limit", "5", "--profile"],
        capture_output=True, check=True, encoding="utf-8",
    )
    wall_ms = (time.perf_counter() - started) * 1000
    result = json.loads(proc.stdout)
    profile = json.loads(proc.stderr)
    return {"wall_ms": wall_ms, "sql_ms": profile["sql_ms"],
            "hits": result["page"]["total"], "result": result}


def comparable(result):
    result = dict(result)
    result.pop("revision")
    summary = dict(result["summary"])
    summary.pop("indexed_at_unix")
    result["summary"] = summary
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--before-root", type=Path, required=True)
    parser.add_argument("--after-root", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--source-index", type=Path, required=True,
                        help="older saved fixture index; both isolated roots must already have their binary signatures")
    parser.add_argument("--repeats", type=int, default=12)
    args = parser.parse_args()
    if args.out.exists():
        parser.error("output path must not exist")
    if args.repeats < 3:
        parser.error("repeats must be at least 3")
    binaries = {"before": args.before.resolve(), "after": args.after.resolve()}
    roots = {"before": args.before_root.resolve(), "after": args.after_root.resolve()}
    source_index = args.source_index.resolve()
    prepared = {name: prepare_index(source_index, root) for name, root in roots.items()}
    report = {
        "source_index_sha256": hashlib.sha256(source_index.read_bytes()).hexdigest(),
        "preparation": prepared,
        "note": "Indexes were converted from an older saved fixture and signatures replaced; source documents were not refreshed under these binaries.",
        "binaries": {name: {"path": str(path), "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
                     for name, path in binaries.items()},
        "roots": {name: str(path) for name, path in roots.items()},
        "index_bytes": {name: (path / ".arp/cache/search/index.sqlite").stat().st_size
                        for name, path in roots.items()},
        "repeats": args.repeats,
        "queries": [],
    }
    for query in QUERIES:
        samples = {"before": [], "after": []}
        for attempt in range(args.repeats + 2):
            order = ("before", "after") if attempt % 2 == 0 else ("after", "before")
            results = {}
            for name in order:
                sample = run(binaries[name], roots[name], query)
                results[name] = comparable(sample["result"])
                if attempt >= 2:
                    samples[name].append({k: v for k, v in sample.items() if k != "result"})
            if results["before"] != results["after"]:
                raise AssertionError(f"different search results for {query}")
        entry = {"query": query, "hits": samples["after"][0]["hits"],
                 "before": samples["before"], "after": samples["after"]}
        for name in ("before", "after"):
            for field in ("wall_ms", "sql_ms"):
                entry[f"{name}_{field}_median"] = statistics.median(s[field] for s in samples[name])
        report["queries"].append(entry)
        print(query, entry["hits"], round(entry["before_wall_ms_median"], 2),
              round(entry["after_wall_ms_median"], 2), flush=True)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
