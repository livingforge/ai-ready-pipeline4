"""Measure a fixed Claude Code transcript and its children; never invoke a model.

Character counts describe recorded text, not active context or billed tokens.
Usage is deduplicated by message ID, including streamed assistant fragments.
"""
import argparse
import collections
import datetime
import hashlib
import json
from pathlib import Path


FIELDS = ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens")


def instant(value):
    result = datetime.datetime.fromisoformat(value.replace("Z", "+00:00"))
    if result.tzinfo is None:
        raise ValueError("timestamps must include a timezone")
    return result


def content_text(value):
    if isinstance(value, str):
        return value
    if isinstance(value, list):
        return "".join(b.get("text", "") for b in value if isinstance(b, dict))
    return ""


def measure(raw, until=None):
    messages = {}
    tool_inputs = {}
    tool_outputs = {}
    handbacks = {}
    omitted = collections.Counter()
    included = []
    seen_rows = set()
    for number, line in enumerate(raw.decode("utf-8-sig").splitlines(), 1):
        if not line.strip():
            continue
        row = json.loads(line)  # Incomplete live writes must be retried, not silently skipped.
        timestamp = row.get("timestamp")
        if until is not None:
            if not timestamp:
                omitted["without_timestamp"] += 1
                continue
            if instant(timestamp) > until:
                omitted["after_cutoff"] += 1
                continue
        key = row.get("uuid", f"line:{number}")
        if key in seen_rows:
            omitted["duplicate_row"] += 1
            continue
        seen_rows.add(key)
        included.append(line)
        message = row.get("message") or {}
        usage = message.get("usage")
        if usage:
            message_id = message.get("id", f"row:{key}")
            entry = messages.setdefault(message_id, {})
            # A single response can be recorded as several assistant fragments.
            for field in FIELDS:
                value = usage.get(field)
                if isinstance(value, int) and not isinstance(value, bool) and value >= 0:
                    entry[field] = max(entry.get(field, 0), value)
        content = message.get("content")
        text = content_text(content)
        if "[Subagent hand-back]" in text:
            handbacks[key] = len(text)
        # Attachments/queue records can duplicate a subsequently delivered message.
        # Only actual message.content is counted as a delivered hand-back.
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                tool_inputs[block["id"]] = (
                    block.get("name", "unknown"),
                    len(json.dumps(block.get("input", {}), ensure_ascii=False, separators=(",", ":"))),
                )
            elif block.get("type") == "tool_result":
                tool_outputs[block["tool_use_id"]] = len(content_text(block.get("content")))
    totals = {field: sum(u.get(field, 0) for u in messages.values()) for field in FIELDS}
    missing = {field: sum(field not in u for u in messages.values()) for field in FIELDS}
    complete_inputs = [sum(u[f] for f in FIELDS[:3]) for u in messages.values() if all(f in u for f in FIELDS[:3])]
    tools = {}
    for tool_id, (name, size) in tool_inputs.items():
        entry = tools.setdefault(name, {"calls": 0, "input_chars": 0, "output_chars": 0})
        entry["calls"] += 1
        entry["input_chars"] += size
        entry["output_chars"] += tool_outputs.get(tool_id, 0)
    return {
        "snapshot_sha256": hashlib.sha256(raw).hexdigest(),
        "selected_rows_sha256": hashlib.sha256("\n".join(included).encode("utf-8")).hexdigest(),
        "included_rows": len(included), "omitted_rows": dict(omitted),
        "api_messages_with_usage": len(messages),
        "observed_usage": totals, "messages_missing_usage_field": missing,
        "cumulative_input_tokens": sum(totals[f] for f in FIELDS[:3]),
        "peak_input_tokens": max(complete_inputs, default=None),
        "tools": tools,
        "unmatched_tool_results": len(set(tool_outputs) - set(tool_inputs)),
        "delivered_handbacks": {"count": len(handbacks), "chars": sum(handbacks.values())},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("transcript", type=Path)
    parser.add_argument("--until", type=instant, help="inclusive ISO-8601 cutoff, applied to parent and children")
    parser.add_argument("--out", type=Path, required=True, help="new report path; existing files are not overwritten")
    options = parser.parse_args()
    parent = options.transcript.resolve(strict=True)
    children = sorted((parent.parent / parent.stem / "subagents").glob("*.jsonl"))
    results = [{"role": "parent" if path == parent else "child", "file": path.name,
                **measure(path.read_bytes(), options.until)} for path in [parent, *children]]
    aggregate = {field: sum(r["observed_usage"][field] for r in results) for field in FIELDS}
    report = {
        "until": options.until.isoformat() if options.until else None,
        "method": "Per-file byte snapshots; unique message IDs within each session, maximum reported field across fragments. Tool characters are non-token diagnostics. No positional phase inference. Empty child files at cutoff are excluded from active session counts.",
        "limitations": "Recorded usage only; missing requests are not inferred. Peak input is not cumulative consumption. Cache categories are not monetary cost. Tool and hand-back character counts are not exhaustive context accounting. Snapshots across files are not atomic; use a common cutoff before capture or stopped sessions. No semantic quality assessment.",
        "sessions_with_usage": sum(r["api_messages_with_usage"] > 0 for r in results),
        "observed_usage": aggregate,
        "cumulative_input_tokens": sum(aggregate[f] for f in FIELDS[:3]),
        "sessions": results,
    }
    with options.out.open("x", encoding="utf-8", newline="\n") as output:
        json.dump(report, output, ensure_ascii=False, indent=2)
        output.write("\n")
    print(json.dumps({"report": str(options.out), "sessions_with_usage": report["sessions_with_usage"],
                      "parent_peak_input_tokens": results[0]["peak_input_tokens"],
                      "cumulative_input_tokens": report["cumulative_input_tokens"]}))


if __name__ == "__main__":
    main()
