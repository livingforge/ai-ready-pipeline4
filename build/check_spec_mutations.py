"""Measure rejection of the three known regressions on a freshly reviewed model.

This tests deterministic guards, not extraction recall or human-reviewed gold accuracy.
Every mutation is saved separately; the adopted model is never changed.
"""
import argparse
import copy
import hashlib
import json
from pathlib import Path
import subprocess
import time


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    root = args.root.resolve()
    model = json.loads(args.model.read_text(encoding="utf-8-sig"))
    if model["schema_version"] != 1:
        raise ValueError("mutation benchmark requires v1")
    args.out.mkdir(parents=True, exist_ok=False)
    cases = [
        ("generations-lower-bound", 7, "世代", "scalar", {"comparison": "gte"}),
        ("period-upper-bound", 90, "日", "period", {"comparison": "lte"}),
        ("mean-to-approximate", 4, "明細", "mean", {"comparison": "approx", "semantics": "scalar"}),
    ]
    results = []
    baseline = subprocess.run([str(root / "arp4.exe"), "spec", "check", "--input", str(args.input.resolve()),
                               "--model", str(args.model.resolve()), "--full"], capture_output=True, encoding="utf-8", cwd=root)
    if baseline.returncode:
        raise ValueError(f"baseline is not ready: {baseline.stdout}")
    for name, amount, unit, semantics, changes in cases:
        candidates = [i for i in model["items"] if i["value"].get("kind") == "quantity"
                      and i["value"]["amount"] == amount and i["value"]["unit"] == unit
                      and i["value"].get("semantics", "scalar") == semantics]
        if len(candidates) != 1:
            raise ValueError(f"{name}: expected one target, found {len(candidates)}")
        mutant = copy.deepcopy(model)
        target = next(i for i in mutant["items"] if i["id"] == candidates[0]["id"])
        target["value"].update(changes)
        path = args.out / f"{name}.model.json"
        path.write_text(json.dumps(mutant, ensure_ascii=False, indent=2), encoding="utf-8")
        report_path = args.out / f"{name}.check.json"
        start = time.monotonic()
        result = subprocess.run([str(root / "arp4.exe"), "spec", "check", "--input", str(args.input.resolve()),
                                 "--model", str(path.resolve()), "--out", str(report_path.resolve())],
                                cwd=root, capture_output=True, encoding="utf-8")
        report = json.loads(report_path.read_text(encoding="utf-8")) if report_path.exists() else {}
        expected_codes = {"quantity_source_mismatch"}
        if name == "mean-to-approximate":
            expected_codes.add("quantity_semantics_in_property")
        detected_codes = [i["code"] for i in report.get("issues", [])
                          if i.get("code") in expected_codes and i.get("item") == target["id"]]
        detected = result.returncode == 2 and bool(detected_codes)
        results.append({"case": name, "item": target["id"], "changes": changes, "detected": detected,
                        "detected_codes": detected_codes,
                        "exit_code": result.returncode, "elapsed_seconds": time.monotonic() - start,
                        "stdout": result.stdout, "stderr": result.stderr})
    (args.out / "results.json").write_text(json.dumps({"scope": "known_mutation_detection_only",
        "baseline_ready": True, "baseline_check": json.loads(baseline.stdout),
        "model_sha256": hashlib.sha256(args.model.read_bytes()).hexdigest(),
        "binary_sha256": hashlib.sha256((root / "arp4.exe").read_bytes()).hexdigest(),
        "cases": results, "detected": sum(r["detected"] for r in results),
        "total": len(results)}, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps({"detected": sum(r["detected"] for r in results), "total": len(results)}))
    raise SystemExit(0 if all(r["detected"] for r in results) else 1)


if __name__ == "__main__":
    main()
