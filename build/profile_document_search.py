"""Measure disjoint search phases on the frozen measurement fixtures.

The fixtures must have been created with measure_document_search.py. Rebuilds
derived indexes and restores the isolated original used for the change probe.
"""
import argparse
import json
from pathlib import Path
import statistics

from measure_document_search import digest, timed, write

PHASES = ["setup_ms", "integrity_ms", "index_update_ms", "sql_ms", "response_ms", "other_ms"]


def refresh(binary, root, rebuild=False):
    command = [str(binary), "documents", "--root", str(root), "search-refresh"]
    if rebuild:
        command.append("--rebuild")
    metrics, stdout, stderr = timed(command, root)
    if metrics["exit_code"]:
        raise RuntimeError(stdout.decode("utf-8") + stderr.decode("utf-8"))
    return {"process": metrics, "response": json.loads(stdout)}


def search(binary, root, query):
    command = [str(binary), "documents", "--root", str(root), "search", query, "--limit", "5", "--profile"]
    metrics, stdout, stderr = timed(command, root)
    if metrics["exit_code"]:
        raise RuntimeError(stdout.decode("utf-8") + stderr.decode("utf-8"))
    response = json.loads(stdout)
    profile = json.loads(stderr)
    assert profile["kind"] == "document-search-profile"
    assert abs(sum(profile[k] for k in PHASES) - profile["total_ms"]) < 0.001
    assert response["summary"]["failed_documents"] == 0
    return {"query": query, "process": metrics, "profile": profile,
            "outside_profile_ms": metrics["wall_ms"] - profile["total_ms"],
            "summary": response["summary"], "hits": response["page"]["total"]}


def summarize(samples):
    keys = PHASES + ["total_ms"]
    mean = {k: statistics.mean(s["profile"][k] for s in samples) for k in keys}
    return {"n": len(samples), "mean": mean,
            "median": {k: statistics.median(s["profile"][k] for s in samples) for k in keys},
            "share_percent": {k: 100 * mean[k] / mean["total_ms"] for k in PHASES},
            "process_mean_ms": statistics.mean(s["process"]["wall_ms"] for s in samples),
            "outside_profile_mean_ms": statistics.mean(s["outside_profile_ms"] for s in samples)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpora", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--binary", type=Path, default=Path("target/release/arp4.exe"))
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    corpora, binary, out = args.corpora.resolve(), args.binary.resolve(), args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    original_report = json.loads((corpora / "report.json").read_text(encoding="utf-8"))
    report = {"binary_sha256": digest(binary), "corpus_sha256": digest(corpora / "corpus.json"),
              "notes": ["Project and sample documents; larger corpora are replicas, not independent production documents.",
                        "Fresh process per query; OS cache not evicted. Index refresh is measured separately. Profile excludes CLI startup/open and diagnostic output.",
                        "Phase shares use means over the same runs, not sums of independently selected medians.",
                        "Search reads the saved index and never refreshes documents; index_update_ms covers read-only transaction completion."],
              "runs": []}
    for old in original_report["runs"]:
        count = old["documents"]
        root = corpora / f"corpus-{count}"
        manifest = json.loads((root / "source-manifest.json").read_text(encoding="utf-8"))
        for entry in manifest:
            source = (root / "docs" / entry["id"]).resolve()
            if not source.is_relative_to(root / "docs") or digest(source) != entry["sha256"]:
                raise RuntimeError(f"fixture differs from frozen original: {source}")
        initial_refresh = refresh(binary, root, rebuild=True)
        assert initial_refresh["response"]["refreshed_documents"] == count
        cold = search(binary, root, "タイムアウト")
        print(f"Profiled initial index: {count} documents", flush=True)
        warm = []
        for query in ["タイムアウト", "在庫引当", "レビュー"]:
            for _ in range(args.repeats):
                sample = search(binary, root, query)
                assert sample["summary"]["refreshed_documents"] == 0
                warm.append(sample)
        no_hits = [search(binary, root, "zzzzNonexistent314159") for _ in range(args.repeats)]
        assert all(s["hits"] == 0 and s["summary"]["refreshed_documents"] == 0 for s in no_hits)
        original = next((root / "docs/manuals").rglob("*.md"))
        raw = original.read_bytes()
        try:
            original.write_bytes(raw + b"\n<!-- profile source change -->\n")
            changed_refresh = refresh(binary, root)
            assert changed_refresh["response"]["refreshed_documents"] == 1
            changed = search(binary, root, "タイムアウト")
            assert changed["summary"]["refreshed_documents"] == 0
        finally:
            original.write_bytes(raw)
        result = {"documents": count, "unique_originals": old["unique_originals"],
              "initial_refresh": initial_refresh, "initial": cold, "warm": warm, "warm_summary": summarize(warm),
              "no_hits": no_hits, "no_hits_summary": summarize(no_hits),
              "one_changed_refresh": changed_refresh, "one_changed": changed}
        report["runs"].append(result)
        write(out / "report.json", report)
        print(json.dumps({"documents": count, "warm": result["warm_summary"]}, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    main()
