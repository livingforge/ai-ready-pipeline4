"""Imports a corpus with arp4 into a fresh project, so its extractions can
be compared with the corpus' records.

    python build/structure_evaluation/run_arp.py CORPUS RUN [--engine auto|windows|ppocr] [--arp4 PATH] [--only pdf|pictures] [--match TEXT ...] [--from RUN] [--jobs N] [--memory GB]

makes RUN/ a project whose sources are CORPUS/pdf/docs and
CORPUS/pictures/docs, imports each folder and writes RUN/run.json with the
time each took and what failed. The PP-OCRv6 models are read from the `ocr`
folder beside the executable. The documents of a folder are imported by
several arp4 side by side (`--jobs`), each into a project of its own, and
what they read is gathered into RUN; the time of a set is the time on the
clock, not that of one arp4 importing all of it.

The documents of RUN are hard links to those of the corpus where the
volume allows (arp4 reads its sources and never writes them), so a run
takes the room of what was read of them alone. On Windows every arp4 runs
in one job object: together they may commit `--memory` GB and no more (an
arp4 that asks for more fails, and the page file is left as it is), and
none outlives this script. RUN/run.json tells the most they committed.
"""

import argparse
import ctypes
import json
import os
import shutil
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


class Job:
    """A Windows job object the arp4 processes run in: a bound on what they
    commit together, and their end when this script ends."""

    class Limits(ctypes.Structure):
        _fields_ = [
            ("PerProcessUserTimeLimit", ctypes.c_int64), ("PerJobUserTimeLimit", ctypes.c_int64), ("LimitFlags", ctypes.c_uint32),
            ("MinimumWorkingSetSize", ctypes.c_size_t), ("MaximumWorkingSetSize", ctypes.c_size_t), ("ActiveProcessLimit", ctypes.c_uint32),
            ("Affinity", ctypes.c_size_t), ("PriorityClass", ctypes.c_uint32), ("SchedulingClass", ctypes.c_uint32),
            ("IoInfo", ctypes.c_uint64 * 6),
            ("ProcessMemoryLimit", ctypes.c_size_t), ("JobMemoryLimit", ctypes.c_size_t),
            ("PeakProcessMemoryUsed", ctypes.c_size_t), ("PeakJobMemoryUsed", ctypes.c_size_t),
        ]

    EXTENDED_LIMIT_INFORMATION = 9
    KILL_ON_JOB_CLOSE, JOB_MEMORY = 0x2000, 0x200

    def __init__(self, gigabytes):
        self.handle = None
        if os.name != "nt":
            return
        self.kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        self.kernel.CreateJobObjectW.restype = ctypes.c_void_p
        self.kernel.CreateJobObjectW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p]
        self.kernel.SetInformationJobObject.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32]
        self.kernel.QueryInformationJobObject.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32, ctypes.c_void_p]
        self.kernel.AssignProcessToJobObject.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
        self.handle = self.kernel.CreateJobObjectW(None, None)
        limits = Job.Limits(LimitFlags=Job.KILL_ON_JOB_CLOSE | Job.JOB_MEMORY, JobMemoryLimit=int(gigabytes * 2**30))
        if not self.handle or not self.kernel.SetInformationJobObject(self.handle, Job.EXTENDED_LIMIT_INFORMATION, ctypes.byref(limits), ctypes.sizeof(limits)):
            raise ctypes.WinError(ctypes.get_last_error())

    def run(self, command, timeout):
        """Runs `command` in the job: its exit code (None when it was ended after `timeout` seconds), and what it wrote."""
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8")
        if self.handle and not self.kernel.AssignProcessToJobObject(self.handle, int(process._handle)):
            process.kill()
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            out, err = process.communicate(timeout=timeout)
            return process.returncode, out, err
        except subprocess.TimeoutExpired:
            process.kill()
            try:
                out, err = process.communicate(timeout=30)
            except subprocess.TimeoutExpired:
                out, err = "", "the process did not end when it was killed"
            return None, out, err

    def peak(self):
        """The most the processes of the job committed together, and the most one of them did, in MB."""
        if not self.handle:
            return None
        limits = Job.Limits()
        if not self.kernel.QueryInformationJobObject(self.handle, Job.EXTENDED_LIMIT_INFORMATION, ctypes.byref(limits), ctypes.sizeof(limits), None):
            return None
        return {"together_mb": limits.PeakJobMemoryUsed >> 20, "one_mb": limits.PeakProcessMemoryUsed >> 20}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("corpus", type=Path)
    parser.add_argument("run", type=Path)
    parser.add_argument("--engine", default="auto")
    parser.add_argument("--arp4", type=Path, help="the arp4 to run (default: target/evaluation/arp4.exe, else target/release/arp4.exe)")
    parser.add_argument("--only")
    parser.add_argument("--match", nargs="+", help="import only the documents whose names hold one of these texts")
    parser.add_argument("--from", dest="carried", type=Path, help="an earlier run: what it read of the documents not imported now is taken over")
    parser.add_argument("--jobs", type=int, default=min(6, os.cpu_count() or 1), help="how many imports run side by side, each on a share of the documents (default: 6, or one a processor where there are fewer)")
    parser.add_argument("--memory", type=float, default=12, help="how many GB the imports may commit together; one that asks for more fails (default: 12)")
    parser.add_argument("--timeout", type=int, default=3600, help="how many seconds the import of one share may take before it is ended and told as failed (default: 3600)")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    if args.arp4 is None:
        args.arp4 = next((p for p in (root / "target/evaluation/arp4.exe", root / "target/release/arp4.exe") if p.exists()), None)
        if args.arp4 is None:
            parser.error("no arp4 built: cargo build --locked --profile evaluation -p arp4-cli")
    # The models of the PP-OCRv6 engine stand in a folder beside the program.
    models = args.arp4.parent / "ocr"
    if not models.exists() and (root / "third-party/ppocr").exists():
        models.mkdir()
        for model in (root / "third-party/ppocr").glob("*.onnx"):
            shutil.copy2(model, models / model.name)
    run = args.run.resolve()
    if run.exists():
        shutil.rmtree(run)
    run.mkdir(parents=True)
    job = Job(args.memory)

    def arp(project, *words, timeout=300):
        """What arp4 answered on standard output and on standard error; an arp4 ended for its time answers nothing."""
        code, out, err = job.run([str(args.arp4), "documents", "--root", str(project), *words], timeout)
        if code is None:
            return "", f"ended after {timeout} seconds; {err[-1000:]}"
        return out, err

    def placed(source, target):
        """`source` at `target`: a hard link, or a copy where the volume has none."""
        try:
            os.link(source, target)
        except OSError:
            shutil.copy2(source, target)

    def imported(project, name, files):
        """Imports `files` of the set `name` into a fresh project, and reads the structure view of its PDFs."""
        project.mkdir(parents=True, exist_ok=True)
        arp(project, "init")
        config = project / ".arp/config.yml"
        text = config.read_text(encoding="utf-8")
        assert "ocr_engine: auto" in text
        config.write_text(text.replace("ocr_engine: auto", f"ocr_engine: {args.engine}"), encoding="utf-8")
        target = project / "docs" / name
        target.mkdir(parents=True)
        for path in files:
            placed(path, target / path.name)
        out, err = arp(project, "import", f"docs/{name}", timeout=args.timeout)
        try:
            answer = json.loads(out)
        except json.JSONDecodeError:
            answer = {"ok": False, "raw": out[-2000:] or err[-2000:], "stderr": err[-2000:]}
        failed = []
        if name == "pdf":
            # The structure view of each PDF: the roles and headings of its cells.
            (project / "structure").mkdir()
            for pdf in sorted(p.name for p in target.glob("*.pdf")):
                out, _ = arp(project, "structure-read", f"pdf/{pdf}", "--proposal", "--out", str(project / "structure" / f"{pdf[:-4]}.yml"))
                if '"ok":true' not in out:
                    failed.append(pdf)
        return answer, failed

    models = sorted(p.name for p in (args.arp4.parent / "ocr").glob("*.onnx"))
    version = subprocess.run([str(args.arp4), "--version"], capture_output=True, text=True).stdout.strip()
    record = {"engine": args.engine, "arp4": version, "models": models, "jobs": args.jobs, "sets": {}}
    for name in ("pdf", "pictures"):
        if args.only and args.only != name:
            continue
        files = sorted(path for path in (args.corpus / name / "docs").iterdir() if not args.match or any(text in path.name for text in args.match))
        # Each job imports a share of the documents into a project of its
        # own; what they read is gathered into the run afterwards. The
        # documents are dealt out in turn, so each share holds every kind.
        jobs = max(1, min(args.jobs, len(files)))
        shares = [files[n::jobs] for n in range(jobs)]
        started = time.time()
        with ThreadPoolExecutor(jobs) as pool:
            done = list(pool.map(lambda share: imported(run / ".jobs" / f"{name}-{share[0]}", name, share[1]), enumerate(shares)))
        seconds = time.time() - started
        summary = {}
        for answer, _ in done:
            for key, value in (answer.get("summary") or {}).items():
                summary[key] = summary.get(key, 0) + value
        for n in range(jobs):
            project = run / ".jobs" / f"{name}-{n}"
            for folder in (Path("docs") / name, Path(".arp/changes") / name, Path("structure")):
                if not (project / folder).exists():
                    continue
                (run / folder).mkdir(parents=True, exist_ok=True)
                for path in (project / folder).iterdir():
                    shutil.move(str(path), str(run / folder / path.name))
        shutil.rmtree(run / ".jobs")
        record["sets"][name] = {
            "documents": len(files), "seconds": round(seconds, 1), "seconds_per_document": round(seconds / max(1, len(files)), 3),
            "summary": summary, "failed": [f for answer, _ in done for f in (answer.get("failed") or [])] or None,
            "ok": all(answer.get("ok") for answer, _ in done), "error": next((answer.get("error") or answer.get("raw") for answer, _ in done if answer.get("error") or answer.get("raw")), None),
        }
        if name == "pdf":
            record["sets"][name]["structure_failed"] = [pdf for _, failed in done for pdf in failed]
        print(name, record["sets"][name]["seconds"], "s", summary)
    if args.carried:
        # What the earlier run read of every other document, as it left it.
        earlier = args.carried.resolve()
        carried = 0
        for name in ("pdf", "pictures"):
            for path in sorted((earlier / "docs" / name).glob("*")):
                if (run / "docs" / name / path.name).exists():
                    continue
                read = earlier / ".arp/changes" / name / path.name / "extraction.json"
                if not read.exists():
                    continue
                for source in (path, read, earlier / "structure" / f"{path.stem}.yml"):
                    if source.exists():
                        target = run / source.relative_to(earlier)
                        target.parent.mkdir(parents=True, exist_ok=True)
                        if source == path:
                            placed(source, target)
                        else:
                            shutil.copy2(source, target)
                carried += 1
        record["carried"] = {"from": earlier.name, "documents": carried}
        print("carried from", earlier.name, carried)
    record["memory"] = {"limit_gb": args.memory, "peak": job.peak()}
    print("memory", record["memory"])
    (run / "run.json").write_text(json.dumps(record, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
