"""Interleave two search binaries on their saved index snapshots."""

import argparse
import json
from pathlib import Path
import shutil
import statistics

from benchmark_search_revision import QUERIES, run


def comparable(response):
    response = dict(response)
    response.pop("revision", None)
    response["summary"] = dict(response["summary"])
    response["summary"].pop("indexed_at_unix", None)
    return response


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--before-binary", type=Path, required=True)
    parser.add_argument("--after-binary", type=Path, required=True)
    parser.add_argument("--before-index", type=Path, required=True)
    parser.add_argument("--after-index", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=20)
    args = parser.parse_args()
    root = args.root.resolve()
    index = root / ".arp/cache/search/index.sqlite"
    versions = {
        "before": (args.before_binary.resolve(), args.before_index.resolve()),
        "after": (args.after_binary.resolve(), args.after_index.resolve()),
    }
    results = {version: {query: [] for query in QUERIES} for version in versions}
    responses = {}
    for round_number in range(args.rounds + 2):
        order = ["before", "after"] if round_number % 2 == 0 else ["after", "before"]
        for version in order:
            binary, source = versions[version]
            shutil.copyfile(source, index)
            for query in QUERIES:
                wall_ms, response, stderr = run(binary, root, "search", query, "--limit", "5", "--profile")
                profile = json.loads(stderr)
                if round_number >= 2:
                    results[version][query].append({"wall_ms": wall_ms, "profile": profile})
                previous = responses.setdefault(query, comparable(response))
                if comparable(response) != previous:
                    raise RuntimeError(f"response differs for {version}: {query}")
    summary = {}
    for version in versions:
        summary[version] = {}
        for query, samples in results[version].items():
            summary[version][query] = {
                "wall_ms": statistics.median(s["wall_ms"] for s in samples),
                "integrity_ms": statistics.median(s["profile"]["integrity_ms"] for s in samples),
                "sql_ms": statistics.median(s["profile"]["sql_ms"] for s in samples),
                "samples": samples,
            }
    args.out.write_text(json.dumps({"rounds": args.rounds, "summary": summary},
                                   ensure_ascii=False, indent=2), encoding="utf-8")
    for query in QUERIES:
        a, b = summary["before"][query], summary["after"][query]
        print(f"{query}: wall {a['wall_ms']:.2f} -> {b['wall_ms']:.2f} ms; "
              f"integrity {a['integrity_ms']:.2f} -> {b['integrity_ms']:.2f} ms; "
              f"SQL {a['sql_ms']:.2f} -> {b['sql_ms']:.2f} ms")


if __name__ == "__main__":
    main()
