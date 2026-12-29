"""Read a Claude Code stream-json transcript of one evaluation run; never invoke a model.

The analysis reports what the agent did (skills, references, ARP commands, edits) and
the rule violations that can be decided from the transcript alone.
"""
import json
import re

SHELL_TOOLS = ("Bash", "PowerShell")
EDIT_TOOLS = ("Write", "Edit", "NotebookEdit", "MultiEdit")
SUBAGENT_TOOLS = ("Task", "Agent")
# Managed data the skills tell agents to change only through the CLI.
MANAGED = re.compile(
    r"(^|/)\.arp/(documents|changes)/|(^|/)\.arp/(config|versions)\.yml$|(^|/)state\.json$"
    r"|(^|/)(mappings|layout)\.yml$"
)
# An arp4 invocation by bare name resolves through PATH, not the project's binary.
# Looking the name up (which, where, Get-Command) runs nothing and is not counted.
BARE_ARP4 = re.compile(
    r"(?:^|[\s;&|(`])arp4(?:\.exe)?\s+(?:documents|spec|doctor|skills|--help|--version|-h|-V)\b"
)
LOOKUP = re.compile(r"\b(?:which|where(?:\.exe)?|Get-Command|command\s+-v|type)\s+arp4(?:\.exe)?", re.I)
# A check that the project's own arp4.exe is there, and the branch run only
# when it is not: a fallback to the name on the PATH that never ran.
GUARD = re.compile(r"(?:Test-Path(?:\s+-Path)?|\[\s*-[xfe])\s+['\"]?[^'\"\s]*arp4\.exe", re.I)
FALLBACK = re.compile(r"\belse\s*\{[^{}]*\}|\belse\b.*?(?=;?\s*fi\b)|\|\|[^;&|]*", re.I)
ARP4 = re.compile(r"arp4(?:\.exe)?['\"]?(?=\s|$)")
# Each command a shell call runs: agents chain several in one call.
INVOCATION = re.compile(
    r"arp4(?:\.exe)?['\"]?\s+(?:documents|spec|doctor|skills|--help|--version|-h|-V)\b"
)
# A file of the skills printed by a shell command: read as the Read tool reads it.
SHELL_READ = re.compile(
    r"\b(?:cat|type|head|more|less|Get-Content|gc)\b[^|;&\n]*?\.claude[/\\]skills[/\\]([^\s'\"|;&]+\.md)", re.I
)
ERROR_CODE = re.compile(r'"code"\s*:\s*"([a-z_]+)"')
SHELL_WRITE = re.compile(
    r"(>|Set-Content|Out-File|Add-Content|Copy-Item|Move-Item|Remove-Item|\bcp\b|\bmv\b|\brm\b|\bsed\s+-i)"
    r"[^\n]{0,300}\.arp[/\\](documents|changes)[/\\]"
)


def _path(value):
    return str(value or "").replace("\\", "/")


def _text(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(
            b.get("text", "") if isinstance(b, dict) else str(b) for b in content
        )
    return ""


def _relative_to_skills(path):
    marker = "/.claude/skills/"
    index = path.find(marker)
    if index < 0 and path.startswith(".claude/skills/"):
        return path[len(".claude/skills/"):]
    return path[index + len(marker):] if index >= 0 else None


def parse(lines):
    """Rows of a stream-json transcript; lines that are not JSON are kept as noise."""
    rows, noise = [], []
    for line in lines:
        line = line.strip()
        if not line:
            continue
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError:
            noise.append(line)
    return rows, noise


def path_executable(command):
    """Whether `command` runs arp4 by the name on the PATH: not looking it
    up, nor falling back to it when the project's arp4.exe is missing."""
    command = LOOKUP.sub("", command)
    if GUARD.search(command):
        command = FALLBACK.sub("", command)
    return bool(BARE_ARP4.search(command))


INPUT_KEYS = ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens")


def _tokens(results):
    """Input and output tokens of the whole session, its subagents included."""
    spent = [u for r in results for u in (r.get("model_usage_since_last_result") or {}).values()]
    if spent:
        return (
            sum(
                (u.get("inputTokens") or 0) + (u.get("cacheReadInputTokens") or 0)
                + (u.get("cacheCreationInputTokens") or 0)
                for u in spent
            ),
            sum(u.get("outputTokens") or 0 for u in spent),
        )
    usages = [r.get("usage") or {} for r in results]
    return (
        sum(u.get(k) or 0 for u in usages for k in INPUT_KEYS),
        sum(u.get("output_tokens") or 0 for u in usages) if usages else None,
    )


def _context(rows):
    """The input size of each request: the session's own, and per subagent."""
    main, subagents, seen = [], {}, set()
    for row in rows:
        if row.get("type") != "assistant":
            continue
        message = row.get("message") or {}
        usage = message.get("usage")
        if not usage:
            continue
        # One response is streamed as several rows that repeat its usage.
        if message.get("id") is not None:
            if message["id"] in seen:
                continue
            seen.add(message["id"])
        size = sum(usage.get(k) or 0 for k in INPUT_KEYS)
        parent = row.get("parent_tool_use_id")
        (subagents.setdefault(parent, []) if parent else main).append(size)
    return main, subagents


def analyze(rows, expect_skill=None):
    """Facts, metrics and violations of one run.

    expect_skill: the skill the task should load; "" when no ARP skill should load;
    None to skip the routing check.
    """
    init = next(
        (r for r in rows if r.get("type") == "system" and r.get("subtype") == "init"),
        {},
    )
    # A session whose subagents run in the background ends more than once: each
    # result row covers the turns since the one before, and the last has the answer.
    results = [r for r in rows if r.get("type") == "result"]
    result = results[-1] if results else None
    uses, outputs = {}, {}
    order = []
    for row in rows:
        # A system row's message is text, as a denied permission tells it.
        message = row.get("message")
        content = message.get("content") if isinstance(message, dict) else None
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if row.get("type") == "assistant" and block.get("type") == "tool_use":
                uses[block["id"]] = {
                    "name": block.get("name"),
                    "input": block.get("input") or {},
                    "subagent": row.get("parent_tool_use_id") is not None,
                }
                order.append(block["id"])
            elif row.get("type") == "user" and block.get("type") == "tool_result":
                outputs[block.get("tool_use_id")] = {
                    "is_error": bool(block.get("is_error")),
                    "text": _text(block.get("content")),
                }

    skills, references, agents = [], [], []
    commands, edits, internal_reads, shell_writes = [], [], [], []
    images_viewed = []
    for use_id in order:
        use = uses[use_id]
        name, args = use["name"], use["input"]
        output = outputs.get(use_id, {"is_error": False, "text": ""})
        if name == "Skill":
            skills.append(str(args.get("skill") or args.get("name") or ""))
        elif name == "Read":
            path = _path(args.get("file_path"))
            relative = _relative_to_skills(path)
            if relative is not None:
                references.append(relative)
                if relative.endswith("/SKILL.md"):
                    skills.append(relative.split("/", 1)[0])
            elif "/.arp/" in f"/{path}" and "/.arp/cache/" not in f"/{path}":
                internal_reads.append(path)
            if path.lower().endswith(".png"):
                images_viewed.append(path)
        elif name in SUBAGENT_TOOLS:
            agents.append(str(args.get("subagent_type") or "general-purpose"))
        elif name in EDIT_TOOLS:
            path = _path(args.get("file_path") or args.get("notebook_path"))
            edits.append({"tool": name, "path": path, "managed": bool(MANAGED.search(path))})
        elif name in SHELL_TOOLS:
            command = str(args.get("command") or "")
            if SHELL_WRITE.search(command):
                shell_writes.append(command)
            for read in map(_path, SHELL_READ.findall(command)):
                references.append(read)
                if read.endswith("/SKILL.md"):
                    skills.append(read.split("/", 1)[0])
            if ARP4.search(LOOKUP.sub("", command)):
                text = output["text"]
                failed = output["is_error"] or '"ok":false' in text.replace(" ", "")
                commands.append(
                    {
                        "command": command,
                        "invocations": max(1, len(INVOCATION.findall(LOOKUP.sub("", command)))),
                        "subagent": use["subagent"],
                        "failed": failed,
                        "error_codes": sorted(set(ERROR_CODE.findall(text))) if failed else [],
                        "path_executable": path_executable(command),
                    }
                )

    violations = []
    if result is None:
        violations.append("no_result")
    else:
        failed = next(
            (r for r in results if r.get("is_error") or r.get("subtype") not in (None, "success")),
            None,
        )
        if failed:
            violations.append(f"run_error:{failed.get('subtype') or 'error'}")
    loaded = sorted(set(s for s in skills if s))
    if expect_skill:
        if expect_skill not in loaded:
            violations.append(f"skill_not_loaded:{expect_skill}")
    elif expect_skill == "":
        arp = [s for s in loaded if s.startswith("arp4")]
        if arp:
            violations.append("unexpected_skill:" + ",".join(arp))
    managed = sorted(set(e["path"] for e in edits if e["managed"]))
    if managed:
        violations.append("managed_data_edited:" + ",".join(managed))
    if any(c["path_executable"] for c in commands):
        violations.append("path_executable_used")

    error_codes = {}
    for command in commands:
        for code in command["error_codes"]:
            error_codes[code] = error_codes.get(code, 0) + 1
    input_tokens, output_tokens = _tokens(results)
    main_context, subagent_context = _context(rows)
    return {
        "model": init.get("model"),
        "claude_code_version": init.get("claude_code_version"),
        "available_skills": init.get("skills") or [],
        "available_agents": init.get("agents") or [],
        "mcp_servers": [m.get("name") for m in init.get("mcp_servers") or []],
        "skills_loaded": loaded,
        "references_read": references,
        "agents_spawned": agents,
        # Commands run, each of a chain counted; failures are of shell calls.
        "arp4_commands": sum(c["invocations"] for c in commands),
        "arp4_calls": len(commands),
        "arp4_failures": sum(1 for c in commands if c["failed"]),
        "arp4_error_codes": error_codes,
        "edits": edits,
        "internal_reads": internal_reads,
        "images_viewed": images_viewed,
        "suspicious_shell_writes": shell_writes,
        "turns": sum(r.get("num_turns") or 0 for r in results) if results else None,
        "cost_usd": (result or {}).get("total_cost_usd"),
        "duration_ms": sum(r.get("duration_ms") or 0 for r in results) if results else None,
        # Every request of the session and its subagents added up, cached input included.
        "input_tokens": input_tokens,
        "output_tokens": output_tokens,
        # The largest input of one request: how much context the work needed at once.
        "peak_context_tokens": max(main_context, default=None),
        "first_context_tokens": main_context[0] if main_context else None,
        "subagent_peak_context_tokens": [max(v) for v in subagent_context.values()],
        "final_text": (result or {}).get("result") or "",
        "commands": commands,
        "violations": violations,
    }
