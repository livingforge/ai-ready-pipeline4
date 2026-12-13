"""Compare warmed sequential and batch search on an existing document project."""
import argparse
import json
from pathlib import Path
import statistics
import subprocess
import time


def main():
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    queries = ["タイムアウト", "在庫引当 先入先出", "/v1/orders"]

    def run(texts):
        start = time.perf_counter()
        proc = subprocess.run(
            [str(args.binary.resolve()), "documents", "search", *texts,
             "--root", str(args.root.resolve()), "--limit", "5", "--profile"],
            capture_output=True, check=True, encoding="utf-8",
        )
        elapsed = (time.perf_counter() - start) * 1000
        return elapsed, json.loads(proc.stdout), json.loads(proc.stderr)

    subprocess.run(
        [str(args.binary.resolve()), "documents", "search-refresh", "--root", str(args.root.resolve())],
        capture_output=True, check=True, encoding="utf-8",
    )
    run(queries)  # Warm the search path; index refresh is outside the timed comparison.
    observations = []
    for repeat in range(3):
        # Alternate ordering to reduce a systematic warm-cache advantage.
        if repeat % 2:
            batch = run(queries)
            singles = [run([q]) for q in queries]
        else:
            singles = [run([q]) for q in queries]
            batch = run(queries)
        for q, single, result in zip(queries, singles, batch[1]["queries"]):
            result = dict(result)
            assert result.pop("query") == q
            assert result == single[1], q
        observations.append({
            "sequential_ms": sum(s[0] for s in singles),
            "batch_ms": batch[0],
            "sequential_profiles": [s[2] for s in singles],
            "batch_profile": batch[2],
        })
    report = {
        "queries": queries, "root": str(args.root.resolve()),
        "output_equal": True, "observations": observations,
        "sequential_median_ms": statistics.median(o["sequential_ms"] for o in observations),
        "batch_median_ms": statistics.median(o["batch_ms"] for o in observations),
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({k: v for k, v in report.items() if k != "observations"}, ensure_ascii=False))


if __name__ == "__main__":
    main()
