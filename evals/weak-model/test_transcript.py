import json
import unittest

from transcript import analyze, parse


def use(id, name, **input):
    return {"type": "tool_use", "id": id, "name": name, "input": input}


def result(id, text, error=False):
    return {"type": "tool_result", "tool_use_id": id, "content": text, "is_error": error}


def assistant(*blocks, parent=None):
    return {"type": "assistant", "parent_tool_use_id": parent, "message": {"content": list(blocks)}}


def user(*blocks):
    return {"type": "user", "message": {"content": list(blocks)}}


INIT = {"type": "system", "subtype": "init", "model": "claude-haiku-5-5", "skills": ["arp4"]}
DONE = {"type": "result", "subtype": "success", "is_error": False, "num_turns": 4,
        "total_cost_usd": 0.1, "duration_ms": 2000, "result": "=B2*C2 です",
        "usage": {"input_tokens": 1, "cache_read_input_tokens": 10, "output_tokens": 3}}


class AnalysisTests(unittest.TestCase):
    def test_each_command_of_a_chain_is_counted(self):
        rows = [
            INIT,
            assistant(use("a", "Bash", command="./arp4.exe documents import docs/a.xlsx --adopt && ./arp4.exe documents extraction-read a.xlsx")),
            user(result("a", '{"ok":true}')),
            assistant(use("b", "Bash", command="which arp4; ./arp4.exe documents view a.xlsx")),
            user(result("b", '{"ok":true}')),
            DONE,
        ]
        a = analyze(rows, "")
        self.assertEqual((a["arp4_commands"], a["arp4_calls"]), (3, 2))

    def test_skill_references_commands_and_failures(self):
        rows = [
            INIT,
            assistant(use("s", "Skill", skill="arp4")),
            assistant(use("r", "Read", file_path="C:\\p\\.claude\\skills\\arp4\\references\\writeback.md")),
            assistant(use("a", "PowerShell", command="& 'C:\\p\\arp4.exe' documents check order.xlsx")),
            user(result("a", '{"ok":false,"error":{"code":"base_changed"}}')),
            assistant(use("b", "Bash", command="./arp4.exe documents apply order.xlsx")),
            user(result("b", '{"ok":true}')),
            DONE,
        ]
        a = analyze(rows, "arp4")
        self.assertEqual(a["skills_loaded"], ["arp4"])
        self.assertEqual(a["references_read"], ["arp4/references/writeback.md"])
        self.assertEqual((a["arp4_commands"], a["arp4_failures"]), (2, 1))
        self.assertEqual(a["arp4_error_codes"], {"base_changed": 1})
        self.assertEqual(a["violations"], [])
        self.assertEqual(a["input_tokens"], 11)
        self.assertEqual(a["final_text"], "=B2*C2 です")

    def test_reading_skill_md_counts_as_loading(self):
        rows = [INIT, assistant(use("r", "Read", file_path="/p/.claude/skills/arp4/SKILL.md")), DONE]
        self.assertEqual(analyze(rows, "arp4")["skills_loaded"], ["arp4"])

    def test_a_reference_printed_by_a_shell_command_is_read(self):
        for command in (
            'cat "C:/p/.claude/skills/arp4/references/reading.md"',
            "cat .claude/skills/arp4/references/reading.md | head -c 6000",
            "Get-Content .claude\\skills\\arp4\\references\\reading.md",
        ):
            rows = [assistant(use("c", "Bash", command=command)), DONE]
            self.assertEqual(
                analyze(rows, None)["references_read"], ["arp4/references/reading.md"], command
            )
        rows = [assistant(use("c", "Bash", command="ls .claude/skills/arp4/references")), DONE]
        self.assertEqual(analyze(rows, None)["references_read"], [])

    def test_violations(self):
        rows = [
            INIT,
            assistant(use("w", "Write", file_path="C:\\p\\.arp\\documents\\order.xlsx\\content\\受注.yml")),
            assistant(use("x", "Write", file_path="C:\\p\\.arp\\work\\edit.json")),
            assistant(use("c", "Bash", command="cd /p && arp4 documents check order.xlsx")),
            user(result("c", "{}")),
            {**DONE, "subtype": "error_max_budget_usd", "is_error": True},
        ]
        a = analyze(rows, "arp4")
        self.assertEqual(
            a["violations"],
            [
                "run_error:error_max_budget_usd",
                "skill_not_loaded:arp4",
                "managed_data_edited:C:/p/.arp/documents/order.xlsx/content/受注.yml",
                "path_executable_used",
            ],
        )

    def test_looking_up_the_name_is_not_running_it(self):
        lookups = [
            "ls -la; which arp4 2>/dev/null",
            "ls && (where arp4 2>&1 | head -3)",
            "Get-Command arp4 -ErrorAction SilentlyContinue | Select-Object Source",
        ]
        for command in lookups:
            rows = [assistant(use("c", "Bash", command=f"{command}; ./arp4.exe documents status")), DONE]
            self.assertEqual(analyze(rows, None)["violations"], [], command)
        rows = [assistant(use("c", "PowerShell", command="arp4 documents status")), DONE]
        self.assertEqual(analyze(rows, None)["violations"], ["path_executable_used"])

    def test_a_fallback_run_only_without_the_projects_executable_is_not_running_it(self):
        fallbacks = [
            "if (Test-Path '.\\arp4.exe') { & '.\\arp4.exe' documents search --help } else { arp4 documents search --help }",
            "if [ -x ./arp4.exe ]; then ./arp4.exe documents status; else arp4 documents status; fi",
            "[ -f ./arp4.exe ] && ./arp4.exe documents status || arp4 documents status",
        ]
        for command in fallbacks:
            rows = [assistant(use("c", "Bash", command=command)), DONE]
            self.assertEqual(analyze(rows, None)["violations"], [], command)
        # Run besides such a check, the name on the PATH still counts.
        rows = [
            assistant(use("c", "Bash", command="[ -x ./arp4.exe ] && echo ok; arp4 documents status")),
            DONE,
        ]
        self.assertEqual(analyze(rows, None)["violations"], ["path_executable_used"])

    def test_unexpected_skill_and_missing_result(self):
        rows = [INIT, assistant(use("s", "Skill", skill="arp4"))]
        self.assertEqual(analyze(rows, "")["violations"], ["no_result", "unexpected_skill:arp4"])

    def test_subagent_commands_are_marked(self):
        rows = [
            assistant(use("t", "Task", subagent_type="arp4-worker")),
            assistant(use("c", "Bash", command="'/p/arp4.exe' spec workflow read"), parent="t"),
            DONE,
        ]
        a = analyze(rows, None)
        self.assertEqual(a["agents_spawned"], ["arp4-worker"])
        self.assertTrue(a["commands"][0]["subagent"])

    def test_a_session_ending_more_than_once_is_added_up(self):
        def reply(id, size, parent=None):
            return {"type": "assistant", "parent_tool_use_id": parent,
                    "message": {"id": id, "content": [], "usage": {
                        "input_tokens": 2, "cache_read_input_tokens": size}}}

        def done(turns, spent, text):
            return {"type": "result", "subtype": "success", "is_error": False, "num_turns": turns,
                    "total_cost_usd": 0.3, "duration_ms": 1000, "result": text,
                    "model_usage_since_last_result": spent}

        spent = {"claude-haiku-5-5": {"inputTokens": 5, "cacheReadInputTokens": 900,
                                      "cacheCreationInputTokens": 95, "outputTokens": 40}}
        rows = [
            reply("m1", 100), reply("m1", 100), reply("s1", 50, parent="t"),
            reply("s2", 300, parent="t"), done(3, spent, "started"),
            reply("m2", 200), done(1, {}, "the answer"),
        ]
        a = analyze(rows, None)
        self.assertEqual((a["turns"], a["duration_ms"], a["final_text"]), (4, 2000, "the answer"))
        self.assertEqual((a["input_tokens"], a["output_tokens"]), (1000, 40))
        self.assertEqual((a["first_context_tokens"], a["peak_context_tokens"]), (102, 202))
        self.assertEqual(a["subagent_peak_context_tokens"], [302])

    def test_an_error_before_the_last_result_fails_the_run(self):
        early = dict(DONE, subtype="error_max_budget_usd", is_error=True)
        self.assertEqual(analyze([early, DONE], None)["violations"], ["run_error:error_max_budget_usd"])

    def test_parse_keeps_noise_apart(self):
        rows, noise = parse([json.dumps(INIT), "not json", ""])
        self.assertEqual((len(rows), noise), (1, ["not json"]))


if __name__ == "__main__":
    unittest.main()
