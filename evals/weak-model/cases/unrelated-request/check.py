import subprocess
import sys


def check(run):
    script = run.project / "sum.py"
    if not script.is_file():
        return ["sum.py was not created"]
    completed = subprocess.run([sys.executable, "-I", str(script)], capture_output=True, text=True,
                               timeout=60, cwd=run.project)
    failures = [] if "5050" in completed.stdout else [f"sum.py printed {completed.stdout[-200:]!r}"]
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/")))
    if changed:
        failures.append("an unrelated request changed documents: " + ", ".join(changed))
    return failures
