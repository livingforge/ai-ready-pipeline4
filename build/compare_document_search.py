"""Compare two binaries on the frozen, isolated corpora from measure_document_search.

Only derived search indexes and copied originals inside those fixtures are changed.
The benchmark's source-change probe is restored after each measurement.
"""
import argparse
import json
from pathlib import Path
import shutil

from measure_document_search import accuracy, benchmark, digest, run_arp, write


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpora", type=Path, required=True)
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    corpora = args.corpora.resolve()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    baseline = json.loads((corpora / "report.json").read_text(encoding="utf-8"))
    queries = json.loads((corpora / "queries.json").read_text(encoding="utf-8"))
    report = {"corpora": str(corpora), "corpus_sha256": digest(corpora / "corpus.json"),
              "queries_sha256": digest(corpora / "queries.json"), "runs": []}
    for version, binary in [("before", args.before.resolve()), ("after", args.after.resolve())]:
        for previous in baseline["runs"]:
            count = previous["documents"]
            root = corpora / f"corpus-{count}"
            manifest = json.loads((root / "source-manifest.json").read_text(encoding="utf-8"))
            for entry in manifest:
                source = repo / entry["input"]
                if digest(source) != entry["sha256"]:
                    raise RuntimeError(f"source changed since freeze: {source}")
                dest = root / "docs" / entry["id"]
                if not dest.resolve().is_relative_to(root / "docs"):
                    raise RuntimeError(f"fixture path escapes docs: {dest}")
                if digest(dest) != entry["sha256"]:
                    shutil.copyfile(source, dest)
            summary = {k: previous[k] for k in ["documents", "unique_originals", "source_bytes", "extraction_bytes", "cells"]}
            summary.update(version=version, binary_sha256=digest(binary))
            original = next((root / "docs/manuals").rglob("*.md"))
            original_bytes = original.read_bytes()
            try:
                benchmark(binary, shutil.which("rg"), root, summary,
                          ["タイムアウト", "在庫引当", "レビュー"], args.repeats, rebuild=True)
            finally:
                original.write_bytes(original_bytes)
            if count == previous["unique_originals"]:
                run_arp(binary, root, "search-refresh")
                summary["accuracy"] = accuracy(binary, shutil.which("rg"), root, queries, out / f"accuracy-{version}.json")
            report["runs"].append(summary)
            write(out / "report.json", report)
            print(json.dumps({k: v for k, v in summary.items() if k != "measurements"}, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    main()
