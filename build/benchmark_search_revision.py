"""Compare saved-index search cost after an explicit refresh.

Run once per binary against the same isolated project. The refresh replaces only
the derived search index; source documents are never modified.
"""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import time


QUERIES = ["タイムアウト", "在庫引当", "レビュー", "zzzzNonexistent314159"]


def run(binary, root, *args):
    started = time.perf_counter()
    process = subprocess.run(
        [str(binary), "documents", "--root", str(root), *args],
        capture_output=True,
        check=False,
    )
    elapsed_ms = (time.perf_counter() - started) * 1000
    if process.returncode:
        raise RuntimeError(process.stdout.decode("utf-8") + process.stderr.decode("utf-8"))
    return elapsed_ms, json.loads(process.stdout), process.stderr


def prepare(binary, root, count):
    if count < 1:
        raise ValueError("document count must be positive")
    root.mkdir(parents=True, exist_ok=False)
    run(binary, root, "init")
    docs = root / "docs"
    for i in range(count):
        (docs / f"document-{i:04}.md").write_text(
            f"# Document {i}\n\n"
            + "タイムアウトは30秒。在庫引当のレビューを記録する。\n" * 30,
            encoding="utf-8",
        )
    for attempt in range(3):
        try:
            run(binary, root, "import", str(docs), "--full")
            break
        except RuntimeError:
            if attempt == 2:
                raise
    prompt = root / "benchmark-prompt.txt"
    prompt.write_text("Performance fixture adoption.\n", encoding="utf-8")
    run(binary, root, "record", "--all", "--model", "benchmark", "--actor", "benchmark",
        "--prompt", str(prompt), "--full")
    run(binary, root, "adopt", "--all", "--full")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--repeats", type=int, default=10)
    parser.add_argument("--create-documents", type=int)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    binary, root = args.binary.resolve(), args.root.resolve()
    if args.create_documents is not None:
        prepare(binary, root, args.create_documents)
    binary_hash = hashlib.sha256(binary.read_bytes()).hexdigest()
    refresh_ms, refresh, _ = run(binary, root, "search-refresh", "--rebuild")
    results = {}
    for query in QUERIES:
        samples = []
        responses = []
        for _ in range(args.repeats + 2):
            wall_ms, response, stderr = run(binary, root, "search", query, "--limit", "5", "--profile")
            profile = json.loads(stderr)
            samples.append({"wall_ms": wall_ms, "profile": profile})
            responses.append(response)
        if any(response != responses[0] for response in responses[1:]):
            raise RuntimeError(f"unstable response: {query}")
        steady = samples[2:]
        results[query] = {
            "hits": responses[0]["page"]["total"],
            "response": responses[0],
            "samples": steady,
            "median_wall_ms": statistics.median(sample["wall_ms"] for sample in steady),
            "median_integrity_ms": statistics.median(sample["profile"]["integrity_ms"] for sample in steady),
            "median_sql_ms": statistics.median(sample["profile"]["sql_ms"] for sample in steady),
        }
    report = {
        "binary_sha256": binary_hash,
        "root": str(root),
        "refresh_ms": refresh_ms,
        "refresh": refresh,
        "repeats": args.repeats,
        "results": results,
    }
    args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    for query, result in results.items():
        print(f"{query}: hits={result['hits']} wall={result['median_wall_ms']:.2f}ms "
              f"integrity={result['median_integrity_ms']:.2f}ms sql={result['median_sql_ms']:.2f}ms")


if __name__ == "__main__":
    main()
