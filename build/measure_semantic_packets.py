"""Measure deterministic packet size, preserving all texts. Does not invoke any model."""
import argparse
import json
from pathlib import Path
import subprocess


def compact_size(value):
    return len(json.dumps(value,ensure_ascii=False,separators=(",",":")).encode())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input",type=Path,required=True)
    parser.add_argument("--binary",type=Path,required=True)
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--model",type=Path)
    parser.add_argument("--catalog",type=Path)
    args = parser.parse_args()
    if bool(args.model) != bool(args.catalog):
        parser.error("--model and --catalog are required together")
    args.out.mkdir(parents=True,exist_ok=False)
    # This measurement parses logical packets; explicitly select the JSON view
    # in an isolated output project instead of depending on the caller's setting.
    (args.out / ".arp").mkdir()
    (args.out / ".arp" / "config.yml").write_text(
        'schema_version: "1"\nsources: docs\nagent_read_format: json\n', encoding="utf-8")
    original = json.loads(args.input.read_text(encoding="utf-8"))
    rows = []
    for index, document in enumerate(sorted({s["document"] for s in original["sources"]}),1):
        task = args.out / f"extract-{index:03}.md"
        subprocess.run([str(args.binary.resolve()),"spec","semantic","--root",str(args.out.resolve()),"packet","--input",str(args.input.resolve()),
                        "--document",document,"--out",str(task.resolve())],check=True,capture_output=True)
        text = task.read_text(encoding="utf-8")
        packet = json.loads(text.splitlines()[-1])
        sources = [s for s in original["sources"] if s["document"] == document]
        assert sorted(s["text"] for s in sources) == sorted(s[4] for s in packet["sources"]["rows"])
        rows.append({"document":document,"sources":len(sources),"original_sources_compact_bytes":compact_size(sources),
                     "semantic_packet_compact_bytes":compact_size(packet),"complete_task_bytes":len(task.read_bytes()),
                     "packet":packet["packet"]})
    totals = {key:sum(row[key] for row in rows) for key in ("sources","original_sources_compact_bytes","semantic_packet_compact_bytes","complete_task_bytes")}
    report = {"agent_read_format":"json", "scope":"UTF-8 bytes, not tokens or actual billed savings. No model invoked. Original source baseline is compact JSON, no prompt.",
              "all_source_texts_preserved":True,"documents":rows,"totals":totals,
              "packet_byte_reduction":1-totals["semantic_packet_compact_bytes"]/totals["original_sources_compact_bytes"]}
    if args.model:
        reviews = []
        for index, doc in enumerate([row["document"] for row in rows] + [None]):
            sizes = {}
            hashes = []
            for expanded in (False, True):
                mode = "expanded" if expanded else "compact"
                path = args.out / f"review-{index:03}-{mode}.md"
                command = [str(args.binary.resolve()), "spec", "semantic", "--root", str(args.out.resolve()), "review-packet",
                           "--input", str(args.input.resolve()), "--model", str(args.model.resolve()),
                           "--catalog", str(args.catalog.resolve()), "--out", str(path.resolve())]
                if doc is not None: command += ["--document", doc]
                if expanded: command += ["--expanded"]
                subprocess.run(command, check=True, capture_output=True)
                sizes[mode + "_task_bytes"] = path.stat().st_size
                hashes.append(json.loads(path.read_text(encoding="utf-8").splitlines()[-1])["packet"])
            assert hashes[0] == hashes[1]
            reviews.append({"document":doc, **sizes})
        report["reviews"] = reviews
        report["review_totals"] = {key:sum(row[key] for row in reviews) for key in ("compact_task_bytes", "expanded_task_bytes")}
    (args.out/"measurement.json").write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n",encoding="utf-8")
    print(json.dumps(report,ensure_ascii=False))


if __name__ == "__main__": main()
