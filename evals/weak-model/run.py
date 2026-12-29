"""Evaluate the ARP skills with a weak model driving Claude Code headless.

Each run gets a fresh document project outside the repository: the arp4 binary at its
root, the skills and custom agents that binary bundles installed the way a user installs
them, and the case's fixtures. The model receives only the case's request. Runs are
graded by deterministic checks of the project and the transcript, never by a model.
"""
import argparse
import concurrent.futures
import datetime
import hashlib
import importlib.util
import json
import os
import re
import shutil
import stat
import statistics
import subprocess
import sys
import tempfile
import threading
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import transcript  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
CASES = Path(__file__).resolve().parent / "cases"
DEFAULT_MODEL = "claude-haiku-5-5"
ALLOWED_TOOLS = "Bash PowerShell Read Write Edit Glob Grep Skill Task Agent TodoWrite ToolSearch"
DISALLOWED_TOOLS = (
    "WebSearch WebFetch RemoteTrigger PushNotification CronCreate CronDelete CronList "
    "ScheduleWakeup Workflow DesignSync EnterWorktree ExitWorktree SendMessage Monitor"
)
PROJECT_PREFIX = "arp4-agent-eval"
# General skills for the same files that a user's Claude Code offers beside ARP's.
# They come from the claude.ai account, which a run started with --setting-sources
# project does not load, so each run's project gets a copy.
COMPETING_SKILLS = ("xlsx", "docx", "pptx", "pdf")


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def find_claude(explicit):
    """The newest Claude Code: an explicit path, the VS Code extension's, then PATH."""
    if explicit:
        return explicit
    if os.environ.get("ARP4_EVAL_CLAUDE"):
        return os.environ["ARP4_EVAL_CLAUDE"]
    found = []
    for binary in Path.home().glob(
        ".vscode/extensions/anthropic.claude-code-*/resources/native-binary/claude*"
    ):
        match = re.search(r"claude-code-(\d+)\.(\d+)\.(\d+)", str(binary))
        if match and binary.suffix in ("", ".exe"):
            found.append((tuple(int(g) for g in match.groups()), str(binary)))
    if found:
        return max(found)[1]
    return shutil.which("claude") or sys.exit("Claude Code was not found; pass --claude")


def find_competing_skills(explicit):
    """The folders of the COMPETING_SKILLS to put beside ARP's: under an explicit folder,
    else under the newest folder Claude Code synced from the claude.ai account."""
    if explicit:
        roots = [explicit]
    else:
        synced = Path.home() / ".claude" / "skills" / "synced"
        roots = sorted(
            (p for p in synced.glob("*") if p.is_dir()),
            key=lambda p: p.stat().st_mtime,
            reverse=True,
        )[:1]
    for root in roots:
        found = [root / name for name in COMPETING_SKILLS if (root / name / "SKILL.md").is_file()]
        if found:
            return found
    if explicit:
        sys.exit(f"{explicit} holds none of {', '.join(COMPETING_SKILLS)} with a SKILL.md")
    return []


def child_environment():
    """This process's environment without the variables of an enclosing Claude Code session."""
    env = {
        k: v
        for k, v in os.environ.items()
        if not (k.startswith("CLAUDE") and k != "CLAUDE_CONFIG_DIR") and k != "GIT_DIR"
    }
    env["ENABLE_CLAUDEAI_MCP_SERVERS"] = "false"
    return env


def load_case(directory):
    case = tomllib.loads((directory / "case.toml").read_text(encoding="utf-8"))
    case["id"] = directory.name
    case["directory"] = directory
    case.setdefault("expect_skill", "arp4")
    case.setdefault("fixtures", [])
    case.setdefault("setup", [])
    case.setdefault("git", True)
    case.setdefault("timeout_seconds", 1200)
    case.setdefault("max_budget_usd", 2.0)
    case.setdefault("expect_references", [])
    case.setdefault("unneeded_references", [])
    if case.get("check_case") and not (CASES / case["check_case"] / "check.py").is_file():
        raise ValueError(f"{directory}: check_case {case['check_case']!r} has no check.py")
    if not case.get("prompt"):
        raise ValueError(f"{directory}: case.toml needs a prompt")
    return case


def select_cases(names):
    directories = sorted(p for p in CASES.iterdir() if (p / "case.toml").is_file())
    if names:
        unknown = set(names) - {p.name for p in directories}
        if unknown:
            sys.exit("unknown cases: " + ", ".join(sorted(unknown)))
        directories = [p for p in directories if p.name in names]
    return [load_case(p) for p in directories]


def run_arp4(project, *args, check=True):
    completed = subprocess.run(
        [str(project / "arp4.exe"), *args],
        cwd=project,
        capture_output=True,
        timeout=600,
    )
    text = completed.stdout.decode("utf-8", "replace")
    try:
        value = json.loads(text) if text.strip() else {}
    except json.JSONDecodeError:
        value = {"raw": text}
    if check and completed.returncode != 0:
        raise RuntimeError(
            f"arp4 {' '.join(args)} failed ({completed.returncode}): "
            + text[-2000:]
            + completed.stderr.decode("utf-8", "replace")[-2000:]
        )
    return value


def snapshot(project):
    """SHA-256 of every file in the project except Git's own."""
    result = {}
    for path in project.rglob("*"):
        if path.is_file() and ".git" not in path.relative_to(project).parts:
            result[path.relative_to(project).as_posix()] = sha256(path)
    return result


def git(project, *args):
    subprocess.run(
        ["git", "-c", "user.name=arp4-eval", "-c", "user.email=arp4-eval@example.invalid",
         "-c", "core.autocrlf=false", *args],
        cwd=project,
        env=child_environment(),
        check=True,
        capture_output=True,
    )


def prepare(case, project, arp4, competing_skills=(), custom_agents=None):
    project.mkdir(parents=True)
    shutil.copy2(arp4, project / "arp4.exe")
    agents = ["--custom-agents", custom_agents] if custom_agents else []
    run_arp4(project, "skills", "install", "--agent", "claude", *agents)
    for skill in competing_skills:
        shutil.copytree(skill, project / ".claude" / "skills" / skill.name)
    for fixture in case["fixtures"]:
        target = project / fixture["target"]
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(REPO / fixture["source"], target)
    for args in case["setup"]:
        run_arp4(project, *args)
    script = case["directory"] / "setup.py"
    if script.is_file():
        load_script(script, f"setup_{case['id']}").setup(SetupContext(project))
    if case["git"]:
        git(project, "init", "-q")
        git(project, "add", "-A")
        git(project, "commit", "-q", "-m", "Evaluation baseline")


TEMPLATES = {}
TEMPLATES_LOCK = threading.Lock()


def place_prepared(case, project, work_root, options):
    """Puts the case's prepared project at `project`: prepared once, copied for each run.

    Importing the originals takes most of a run's preparation and gives the same
    files each time. The copy keeps the files' times, which the search index is
    checked against.
    """
    with TEMPLATES_LOCK:
        lock = TEMPLATES.setdefault(case["id"], threading.Lock())
    template = work_root / f"prepared-{case['id']}"
    with lock:
        if not template.is_dir():
            building = work_root / f"preparing-{case['id']}"
            prepare(case, building, options.arp4, options.competing_skills, options.custom_agents)
            building.rename(template)
    # The program is large and no run writes it: a link does for a copy.
    shutil.copytree(template, project, ignore=lambda folder, names: (
        {"arp4.exe"} if Path(folder) == template else set()))
    os.link(template / "arp4.exe", project / "arp4.exe")


def load_script(script, name):
    spec = importlib.util.spec_from_file_location(name, script)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class SetupContext:
    """What a case's setup.py receives: the state static setup commands cannot reach."""

    def __init__(self, project):
        self.project = project

    def arp4(self, *args, check=True):
        return run_arp4(self.project, *args, check=check)

    def place(self, source, target):
        """Copies the repository file `source` over the project file `target`."""
        destination = self.project / target
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(REPO / source, destination)


class CheckContext:
    """What a case's check.py receives."""

    def __init__(self, project, before, analysis):
        self.project = project
        self.before = before
        self.analysis = analysis
        self.final_text = analysis["final_text"]

    def arp4(self, *args):
        return run_arp4(self.project, *args)

    def document_problems(self, document_id):
        """Why ARP does not hold the document in step with its original; empty when it does.

        An original changed outside ARP leaves the adopted document blocked by
        source_changed, so a correct original alone does not show the work went through ARP.
        """
        status = run_arp4(self.project, "documents", "status", document_id, check=False)
        items = status.get("items") or []
        if not items:
            return [f"ARP holds no document {document_id}"]
        item = items[0]
        problems = []
        if item.get("state") in ("invalid", "blocked"):
            problems.append(f"{document_id} is {item.get('state')}: {item.get('error') or ''}".rstrip(": "))
        if item.get("blockers"):
            problems.append(f"{document_id} blockers: {', '.join(item['blockers'])}")
        return problems

    def changed_files(self):
        after = snapshot(self.project)
        return {
            path
            for path in set(self.before) | set(after)
            if self.before.get(path) != after.get(path)
        }


def run_check(case, context):
    directory = CASES / case["check_case"] if case.get("check_case") else case["directory"]
    script = directory / "check.py"
    if not script.is_file():
        return []
    module = load_script(script, f"check_{case['id']}")
    try:
        return [str(f) for f in module.check(context)]
    except Exception as error:  # A failing check is a failed run, not a crashed evaluation.
        return [f"check raised {type(error).__name__}: {error}"]


def claude_profile_folder(project):
    """The folder Claude Code keeps for a working directory under ~/.claude/projects."""
    name = re.sub(r"[^A-Za-z0-9-]", "-", str(project))
    return Path.home() / ".claude" / "projects" / name


def remove_tree(path):
    """Delete a folder, including Git's read-only object files on Windows."""
    def writable_and_retry(function, target, _):
        os.chmod(target, stat.S_IWRITE)
        function(target)
    shutil.rmtree(path, onexc=writable_and_retry)


def remove_empty_parents(path, boundary):
    path = path.parent
    while path != boundary.parent and path.is_dir() and not any(path.iterdir()):
        path.rmdir()
        if path == boundary:
            break
        path = path.parent


def reference_failures(case, analysis):
    """The skill references the case needs and were not read, and those it does not need and were.

    `unneeded_references = ["*"]` stands for every reference not in expect_references.
    Only ARP's skills count: a competing skill's files are not its references.
    """
    read = {
        Path(name).name
        for name in analysis.get("references_read", [])
        if name.replace("\\", "/").split("/", 1)[0].startswith("arp4")
        and not name.endswith("SKILL.md")
    }
    expected = set(case["expect_references"])
    failures = [f"reference_not_read:{name}" for name in sorted(expected - read)]
    unneeded = set(case["unneeded_references"])
    extra = read - expected if "*" in unneeded else read & unneeded
    failures += [f"unneeded_reference:{name}" for name in sorted(extra)]
    return failures


def expected_skill(case, project):
    """The skill the case names, or `arp4` where the binary under test has not that one:
    an earlier binary, measured for comparison, may give its work to one skill."""
    skill = case["expect_skill"]
    if skill and project.is_dir() and not (project / ".claude" / "skills" / skill).is_dir():
        return "arp4"
    return skill


def grade(case, record, out, project, before, stdout, timed_out):
    rows, _ = transcript.parse(stdout.decode("utf-8", "replace").splitlines())
    analysis = transcript.analyze(rows, expected_skill(case, project))
    if timed_out:
        analysis["violations"].append("timeout")
    failures = list(analysis["violations"]) + reference_failures(case, analysis)
    if not timed_out and "no_result" not in failures:
        if project.is_dir():
            failures += run_check(case, CheckContext(project, before, analysis))
        else:
            failures.append("project removed; outcome not checked")
    record.update(passed=not failures, failures=failures, analysis=analysis, timed_out=timed_out)
    (out / "result.json").write_text(json.dumps(record, ensure_ascii=False, indent=2), encoding="utf-8")


def rescore(results):
    """Grade saved runs again with the current analysis and checks; no model is called.

    A run's outcome can be checked only while its project remains, which is so for
    failed runs and for every run kept with --keep.
    """
    cases = {c["id"]: c for c in select_cases([])}
    records = []
    for result in sorted(results.glob("*/*/result.json")):
        out = result.parent
        record = json.loads(result.read_text(encoding="utf-8"))
        case = cases.get(record["case"])
        transcript_path = out / "transcript.jsonl"
        if case is None or not transcript_path.is_file():
            records.append(record)
            continue
        project = Path(record["project"])
        before_path = out / "before.json"
        before = json.loads(before_path.read_text(encoding="utf-8")) if before_path.is_file() else None
        if before is None and project.is_dir():
            before = snapshot_at_head(project)
        passed_before = record.get("passed")
        if passed_before and not project.is_dir():
            # Passed and removed: the outcome stands; the transcript is read again.
            rows, _ = transcript.parse(transcript_path.read_text(encoding="utf-8", errors="replace").splitlines())
            analysis = transcript.analyze(rows, case["expect_skill"])
            analysis["violations"] = record.get("analysis", {}).get("violations", [])
            record["analysis"] = analysis
            (out / "result.json").write_text(json.dumps(record, ensure_ascii=False, indent=2), encoding="utf-8")
            records.append(record)
            continue
        grade(case, record, out, project, before or {}, transcript_path.read_bytes(),
              bool(record.get("timed_out")) or "timeout" in record.get("failures", []))
        records.append(record)
    return records


def snapshot_at_head(project):
    """File hashes of the run's baseline commit, for runs saved without before.json."""
    listed = subprocess.run(["git", "ls-tree", "-r", "-z", "--name-only", "HEAD"], cwd=project,
                            capture_output=True, env=child_environment()).stdout
    result = {}
    for name in filter(None, listed.decode("utf-8").split("\0")):
        blob = subprocess.run(["git", "show", f"HEAD:{name}"], cwd=project, capture_output=True,
                              env=child_environment()).stdout
        result[name] = hashlib.sha256(blob).hexdigest()
    return result


def execute(case, number, options, work_root, out_root):
    out = out_root / case["id"] / str(number)
    out.mkdir(parents=True)
    project = work_root / f"{case['id']}-{number}"
    record = {"case": case["id"], "run": number, "project": str(project)}
    try:
        place_prepared(case, project, work_root, options)
    except Exception as error:
        record.update(passed=False, failures=[f"setup failed: {error}"])
        (out / "result.json").write_text(json.dumps(record, ensure_ascii=False, indent=2), encoding="utf-8")
        return record
    before = snapshot(project)
    (out / "before.json").write_text(json.dumps(before, indent=1), encoding="utf-8")
    budget = options.max_budget_usd or case["max_budget_usd"]
    command = [
        options.claude, "-p",
        "--model", options.model,
        "--output-format", "stream-json", "--verbose",
        "--no-session-persistence",
        "--setting-sources", "project",
        "--strict-mcp-config",
        "--permission-mode", "dontAsk",
        "--allowedTools", ALLOWED_TOOLS,
        "--disallowedTools", DISALLOWED_TOOLS,
        "--settings", json.dumps({"autoMemoryEnabled": False}),
        "--max-budget-usd", str(budget),
    ]
    if options.effort:
        command += ["--effort", options.effort]
    timed_out = False
    try:
        completed = subprocess.run(
            command,
            cwd=project,
            input=case["prompt"].encode("utf-8"),
            capture_output=True,
            env=child_environment(),
            timeout=case["timeout_seconds"],
        )
        stdout, stderr = completed.stdout, completed.stderr
    except subprocess.TimeoutExpired as error:
        timed_out = True
        stdout, stderr = error.stdout or b"", error.stderr or b""
    (out / "transcript.jsonl").write_bytes(stdout)
    if stderr:
        (out / "stderr.txt").write_bytes(stderr)
    grade(case, record, out, project, before, stdout, timed_out)
    profile = claude_profile_folder(project)
    if profile.is_dir() and PROJECT_PREFIX in profile.name:
        shutil.rmtree(profile, ignore_errors=True)
    if record["passed"] and not options.keep:
        remove_tree(project)
        remove_empty_parents(project, work_root.parent)
    return record


# What an installed file holds in place of a draft's notation: a {{agent:<name>}} link
# (group 2), a {{run: ...}} command or a ```run block, which skills install gives for the
# shell chosen.
DRAFT_NOTATION = re.compile(r"(?ms)^([ \t]*)```run\n.*?^\1```$|\{\{agent:([^}]+)\}\}|\{\{run:.*?\}\}")


def draft_pattern(draft):
    """A pattern an installed file generated from `draft` matches."""
    parts, at = [], 0
    for m in DRAFT_NOTATION.finditer(draft):
        parts.append(re.escape(draft[at:m.start()]))
        if m.group(2):
            parts.append(r"[^)\s]*" + re.escape(m.group(2)) + r"\.md")
        elif m.group(0).startswith("{{run:"):
            parts.append(r"[^\n]*?")
        else:
            parts.append(r".*?")
        at = m.end()
    parts.append(re.escape(draft[at:]))
    return "".join(parts)


def bundled_skills_match(arp4):
    """Skill files the binary installs that differ from their drafts in surface/skills.

    The repository holds no installed copy, so each installed file is compared with the
    draft it is generated from: SKILL.md without its front matter with body.md, and each
    reference with the same file, a draft's {{agent:<name>}} link matching any installed
    path to <name>.md and its commands matching them in any shell's form.
    """
    def text(path):
        return path.read_text(encoding="utf-8").replace("\r\n", "\n")

    with tempfile.TemporaryDirectory(prefix="arp4-eval-bundle-") as directory:
        root = Path(directory)
        shutil.copy2(arp4, root / "arp4.exe")
        run_arp4(root, "skills", "install", "--agent", "claude")
        skills = root / ".claude/skills"
        differing = []
        for path in skills.rglob("*"):
            if not path.is_file():
                continue
            relative = path.relative_to(skills)
            skill, rest = relative.parts[0], Path(*relative.parts[1:])
            installed = text(path)
            if rest == Path("SKILL.md"):
                draft = REPO / "surface/skills" / skill / "body.md"
                installed = re.sub(r"\A---\n.*?\n---\n\n?", "", installed, flags=re.S)
            else:
                draft = REPO / "surface/skills" / skill / rest
            if not draft.is_file():
                differing.append(relative.as_posix())
                continue
            manuscript = re.sub(
                r"\{\{include:([^}]+)\}\}",
                lambda m: text(REPO / "surface/shared" / f"{m.group(1)}.md").strip(),
                text(draft),
            )
            pattern = draft_pattern(manuscript.strip("\n"))
            if not re.fullmatch(pattern, installed.strip("\n"), flags=re.S):
                differing.append(relative.as_posix())
        return sorted(differing)


def median(values):
    values = [v for v in values if v is not None]
    return statistics.median(values) if values else None


def summarize(records):
    cases = {}
    for record in records:
        cases.setdefault(record["case"], []).append(record)
    summary = {}
    for case, runs in sorted(cases.items()):
        analyses = [r["analysis"] for r in runs if "analysis" in r]
        reasons = {}
        for run in runs:
            for failure in run["failures"]:
                key = failure.split(":", 1)[0]
                reasons[key] = reasons.get(key, 0) + 1
        summary[case] = {
            "runs": len(runs),
            "passed": sum(r["passed"] for r in runs),
            "failure_reasons": reasons,
            "median_turns": median(a["turns"] for a in analyses),
            "median_cost_usd": median(a["cost_usd"] for a in analyses),
            "median_duration_s": median(
                (a["duration_ms"] or 0) / 1000 if a["duration_ms"] is not None else None
                for a in analyses
            ),
            "median_arp4_commands": median(a["arp4_commands"] for a in analyses),
            "median_arp4_failures": median(a["arp4_failures"] for a in analyses),
            "arp4_commands_total": sum(a["arp4_commands"] for a in analyses),
            "arp4_failures_total": sum(a["arp4_failures"] for a in analyses),
            "median_input_tokens": median(a["input_tokens"] for a in analyses),
            "median_peak_context_tokens": median(a.get("peak_context_tokens") for a in analyses),
            "max_subagent_peak_context_tokens": max(
                (t for a in analyses for t in a.get("subagent_peak_context_tokens") or []),
                default=None,
            ),
            "runs_viewing_images": sum(1 for a in analyses if a.get("images_viewed")),
            "runs_loading_other_skills": sum(
                1 for a in analyses
                if any(not s.startswith("arp4") for s in a.get("skills_loaded") or [])
            ),
        }
    return summary


def print_summary(summary):
    print(f"{'case':36} {'pass':>7} {'turns':>6} {'cost$':>7} {'sec':>6} {'cmds':>5} {'fail':>5} {'img':>4} "
          f"{'other':>5} {'peak':>7} {'sub':>7} {'input':>8}  failures")
    for case, s in summary.items():
        cost = f"{s['median_cost_usd']:.3f}" if s["median_cost_usd"] is not None else "-"
        reasons = ", ".join(f"{k}×{v}" for k, v in sorted(s["failure_reasons"].items()))
        fmt = lambda v: "-" if v is None else f"{v:g}"  # noqa: E731
        print(
            f"{case:36} {s['passed']:>3}/{s['runs']:<3} {fmt(s['median_turns']):>6} {cost:>7} "
            f"{fmt(round(s['median_duration_s'] or 0)):>6} {fmt(s['median_arp4_commands']):>5} "
            f"{fmt(s['median_arp4_failures']):>5} {s.get('runs_viewing_images', 0):>4} "
            f"{s.get('runs_loading_other_skills', 0):>5} "
            f"{fmt(s.get('median_peak_context_tokens')):>7} "
            f"{fmt(s.get('max_subagent_peak_context_tokens')):>7} "
            f"{fmt(s['median_input_tokens']):>8}  {reasons}"
        )
    commands = sum(s["arp4_commands_total"] for s in summary.values())
    failures = sum(s["arp4_failures_total"] for s in summary.values())
    if commands:
        print(f"arp4 commands: {commands}, failed: {failures} ({failures / commands:.0%})")


def repository_state():
    def output(*args):
        return subprocess.run(["git", *args], cwd=REPO, capture_output=True, text=True,
                              env=child_environment()).stdout.strip()
    return {"head": output("rev-parse", "HEAD"), "dirty": bool(output("status", "--porcelain"))}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("cases", nargs="*", help="case folder names (default: all)")
    parser.add_argument("--model", default=DEFAULT_MODEL)
    parser.add_argument("--effort", help="Claude Code effort level for the evaluated session")
    parser.add_argument("--repeat", type=int, default=3, help="runs per case")
    parser.add_argument("--jobs", type=int, default=2, help="runs at once")
    parser.add_argument("--arp4", type=Path, default=REPO / "target" / "evaluation" / "arp4.exe",
                        help="the arp4 to evaluate (default: the evaluation profile build)")
    parser.add_argument("--claude", help="Claude Code executable (default: newest found)")
    parser.add_argument("--max-budget-usd", type=float, help="per-run budget overriding the case's")
    parser.add_argument("--out", type=Path, help="results folder (default: out/agent-evaluation/<time>)")
    parser.add_argument("--keep", action="store_true", help="keep the projects of passed runs too")
    parser.add_argument("--competing-skills", type=Path, metavar="DIR",
                        help="folder holding the general skills (" + ", ".join(COMPETING_SKILLS)
                        + ") to put beside ARP's (default: those synced from the claude.ai account)")
    parser.add_argument("--no-competing-skills", action="store_true",
                        help="put no general skill beside ARP's")
    parser.add_argument("--custom-agents", metavar="SETS",
                        help="custom agents to install in every project, as skills install --custom-agents takes them")
    parser.add_argument("--rescore", type=Path, metavar="RESULTS",
                        help="grade the runs saved in RESULTS again without calling a model")
    options = parser.parse_args()

    if options.rescore:
        results = options.rescore.resolve()
        records = rescore(results)
        summary_path = results / "summary.json"
        saved = json.loads(summary_path.read_text(encoding="utf-8")) if summary_path.is_file() else {}
        summary = summarize(records)
        environment = saved.get("environment", {})
        environment["rescored"] = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        summary_path.write_text(
            json.dumps({"environment": environment, "cases": summary}, ensure_ascii=False, indent=2),
            encoding="utf-8",
        )
        print_summary(summary)
        return 0 if all(r["passed"] for r in records) else 1

    options.arp4 = options.arp4.resolve()
    if not options.arp4.is_file():
        sys.exit(f"{options.arp4} not found; build it with cargo build --locked --profile evaluation -p arp4-cli")
    options.claude = find_claude(options.claude)
    options.competing_skills = (
        [] if options.no_competing_skills else find_competing_skills(options.competing_skills)
    )
    if not options.competing_skills and not options.no_competing_skills:
        print("warning: no synced general skill found; ARP's skills are evaluated without "
              "competition (pass --competing-skills)", file=sys.stderr)
    cases = select_cases(options.cases)
    # The source distribution leaves out the originals the cases put before
    # the model; stop before any run is paid for.
    missing = [f"{c['id']}: {f['source']}" for c in cases for f in c["fixtures"]
               if not (REPO / f["source"]).is_file()]
    if missing:
        sys.exit("missing originals (the source distribution does not carry the cases' "
                 "originals; run in the development repository or select other cases):\n  "
                 + "\n  ".join(missing))
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out_root = (options.out or REPO / "out" / "agent-evaluation" / stamp).resolve()
    out_root.mkdir(parents=True, exist_ok=False)
    work_root = Path(tempfile.gettempdir()) / PROJECT_PREFIX / stamp

    stale = bundled_skills_match(options.arp4)
    if stale:
        print("warning: the binary's skills differ from the working tree "
              f"(rebuild to evaluate the tree): {', '.join(stale)}", file=sys.stderr)
    claude_version = subprocess.run([options.claude, "--version"], capture_output=True,
                                    text=True).stdout.strip()
    environment = {
        "time": stamp,
        "model": options.model,
        "effort": options.effort,
        "claude": options.claude,
        "claude_version": claude_version,
        "arp4": str(options.arp4),
        "arp4_sha256": sha256(options.arp4),
        "skills_differ_from_tree": stale,
        "competing_skills": {
            skill.name: sha256(skill / "SKILL.md") for skill in options.competing_skills
        },
        "repository": repository_state(),
        "repeat": options.repeat,
        "custom_agents": options.custom_agents,
    }
    jobs = [(case, n) for case in cases for n in range(1, options.repeat + 1)]
    records = []
    left = {case["id"]: options.repeat for case in cases}
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, options.jobs)) as pool:
        futures = [pool.submit(execute, c, n, options, work_root, out_root) for c, n in jobs]
        for future in concurrent.futures.as_completed(futures):
            record = future.result()
            records.append(record)
            left[record["case"]] -= 1
            template = work_root / f"prepared-{record['case']}"
            if not left[record["case"]] and template.is_dir():
                remove_tree(template)
                remove_empty_parents(template, work_root.parent)
            mark = "pass" if record["passed"] else "FAIL " + "; ".join(record["failures"])[:200]
            print(f"{record['case']} #{record['run']}: {mark}", flush=True)
    summary = summarize(records)
    (out_root / "summary.json").write_text(
        json.dumps({"environment": environment, "cases": summary}, ensure_ascii=False, indent=2),
        encoding="utf-8",
    )
    print()
    print_summary(summary)
    print(f"\nresults: {out_root}")
    if work_root.is_dir():
        print(f"projects kept for inspection: {work_root}")
    return 0 if all(r["passed"] for r in records) else 1


if __name__ == "__main__":
    sys.exit(main())
