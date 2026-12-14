"""A registry whose records, one a paragraph, quote v1, approved by 佐藤.

Made with the spec commands, as a person would: capture v1's extraction, a
model observing each paragraph (the headings excluded), IDs, the registry
and an approval.
"""
import json
import tempfile
from pathlib import Path

EARLIER = "バックアップ運用_v1.md"


def setup(run):
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)

        def write(name, value):
            (work / name).write_text(json.dumps(value, ensure_ascii=False), encoding="utf-8")
            return str(work / name)

        bundle = str(work / "bundle.json")
        captured = run.arp4("spec", "capture", "--extraction",
                            f".arp/documents/{EARLIER}/extraction.json", "--root", ".",
                            "--out", bundle)
        sources = json.loads(Path(bundle).read_text(encoding="utf-8"))["sources"]
        items, exclusions, plan = [], [], {}
        for n, source in enumerate(sources, 1):
            text = source["text"]
            span = {"source": source["id"], "start": 0, "end": len(text), "quote": text}
            if text.startswith("#"):
                exclusions.append({"evidence": span, "reason": "見出し"})
                continue
            items.append({"id": f"tmp{n}", "name": text[:10], "kind": "observation",
                          "subject": "バックアップ", "property": text[:10],
                          "condition": {"basis": "unspecified"},
                          "value": {"kind": "text", "text": text}, "statement": text,
                          "requirements": [], "evidence": [span]})
            plan[f"tmp{n}"] = {"action": "new", "reason": "初版"}
        model = write("model.json", {
            "schema_version": 1, "input_hash": captured["input_hash"], "items": items,
            "exclusions": exclusions, "decisions": [],
            "audits": [{"source": s["id"], "reviewer": "佐藤", "rationale": "確認"} for s in sources],
        })
        assigned = str(work / "assigned.json")
        run.arp4("spec", "assign-ids", "--input", bundle, "--model", model,
                 "--plan", write("plan.json", {"reviewer": "佐藤", "items": plan}),
                 "--out", assigned)
        ids = [item["id"] for item in json.loads(Path(assigned).read_text(encoding="utf-8"))["items"]]
        catalog = write("catalog.json", {
            "actor": "佐藤", "reason": "分類", "modules": {"backup": "バックアップ"},
            "open_issues": [], "open_issue_documents": {},
            "entries": {i: {"category": "observation", "module": "backup"} for i in ids},
        })
        made = run.arp4("spec", "registry", "init", "--input", bundle, "--model", assigned,
                        "--catalog", catalog, "--project", "バックアップ運用")
        run.arp4("spec", "registry", "apply", "--change", write("change.json", {
            "base_hash": made["summary"]["base_hash"], "actor": "佐藤", "reason": "確認",
            "approve": [{"id": i, "reason": "確認"} for i in ids],
        }))
