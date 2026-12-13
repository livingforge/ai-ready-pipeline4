"""Create a new, isolated validation run from original Excel files.

Usage: python build/prepare_spec_validation.py --out <検証用フォルダー>/v1-validation
Existing destinations are refused; checkpoints and logs are retained for Claude review.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import time
import zipfile


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--corpus", type=Path, help="Excel corpus; defaults to examples/sales-corpus")
    parser.add_argument("--binary", type=Path, help="Built arp4 binary")
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    root = args.out.resolve()
    root.mkdir(parents=True, exist_ok=False)
    (root / "logs").mkdir()
    shutil.copy2(args.binary or repo / "target/debug/arp4.exe", root / "arp4.exe")
    shutil.copytree(args.corpus or repo / "examples/sales-corpus", root / "corpus")
    shutil.copy2(repo / "docs/reference/specifications.md", root / "specifications-guide.md")
    shutil.copy2(__file__, root / "prepare_spec_validation.py")
    save(root / "claude-settings.json", {"disableAllHooks": True})
    save(root / "mcp-empty.json", {"mcpServers": {}})

    def run(label, *arguments):
        start = time.monotonic()
        result = subprocess.run([str(root / "arp4.exe"), *map(str, arguments)], cwd=root,
                                capture_output=True, encoding="utf-8")
        save(root / "logs" / (label + ".json"), {
            "arguments": arguments, "exit_code": result.returncode,
            "elapsed_seconds": time.monotonic() - start,
            "stdout": result.stdout, "stderr": result.stderr})
        if result.returncode:
            raise RuntimeError(f"{label}: {result.stdout} {result.stderr}")
        return json.loads(result.stdout)

    run("doctor", "doctor")
    run("skills", "skills", "install", "--root", ".", "--agent", "claude")
    run("init", "documents", "init", "--sources", "corpus", "--root", ".")
    run("prompt", "spec", "prompt", "--out", "extraction-prompt.md")
    run("schema", "spec", "schema", "--out", "model-schema.json")
    files = sorted(p for p in (root / "corpus").rglob("*") if p.suffix.lower() in (".xlsx", ".xlsm"))
    inventory = []
    for index, path in enumerate(files, 1):
        relative = path.relative_to(root).as_posix()
        # The document ID is the path below corpus/; the label names logs and work folders.
        label = f"doc-{index:03}"
        response = run(f"import-{label}", "documents", "import", relative, "--root", ".")
        with zipfile.ZipFile(path) as archive:
            unparsed = [n for n in archive.namelist() if n.startswith(("xl/media/", "xl/drawings/", "xl/charts/")) and not n.endswith("/")]
        inventory.append({"id": response["document_id"], "label": label, "path": relative,
                          "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                          "unparsed_package_parts": unparsed,
                          "response": response})
        save(root / "inventory.json", inventory)
    extractions = {}
    for path in (root / ".arp/changes").rglob("extraction.json"):
        extractions[json.loads(path.read_text(encoding="utf-8"))["document_id"]] = path.relative_to(root).as_posix()
    for entry in inventory:
        entry["extraction"] = extractions[entry["id"]]
        folder = root / "documents" / entry["label"]
        folder.mkdir(parents=True)
        relative = folder.relative_to(root).as_posix()
        captured = run(f"capture-{entry['label']}", "spec", "capture", "--extraction", entry["extraction"], "--out", f"{relative}/input.json")
        entry["input_hash"] = captured["input_hash"]
        entry["sources"] = captured["sources"]
        run(f"sources-{entry['label']}", "spec", "sources", "--input", f"{relative}/input.json", "--out", f"{relative}/sources.md")
    save(root / "inventory.json", inventory)
    run("capture-all", "spec", "capture", "--extraction", *extractions.values(), "--out", "input-all.json")
    (root / "tasks").mkdir()
    for entry in inventory:
        run(f"packet-{entry['label']}", "spec", "semantic", "packet", "--input", "input-all.json",
            "--document", entry["id"], "--out", f"tasks/extract-{entry['label']}.md")
    save(root / "build.json", {
        "commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip(),
        "binary_sha256": hashlib.sha256((root / "arp4.exe").read_bytes()).hexdigest(),
        "documents": len(files), "fresh_import": True,
        "sources": sum(e["sources"] for e in inventory)})
    (root / "source-changes.patch").write_bytes(subprocess.check_output(["git", "diff", "HEAD", "--"], cwd=repo))
    # Include new source files too: git diff alone does not contain untracked additions.
    (root / "source").mkdir()
    for relative in ["contracts/specification-schema.json", "surface/prompts/specifications.md", "surface/prompts/semantic.md", "surface/prompts/semantic-review.md"]:
        shutil.copy2(repo / relative, root / "source" / Path(relative).name)
    shutil.copytree(repo / "crates/arp4-cli/src", root / "source/src")
    print(json.dumps({"root": str(root), "documents": len(files), "sources": sum(e["sources"] for e in inventory)}))


if __name__ == "__main__":
    main()
