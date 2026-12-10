import json
import unittest

from measure_agent_context import instant, measure


class MeasurementTests(unittest.TestCase):
    def test_cutoff_and_streamed_usage_are_not_double_counted(self):
        usage = dict(input_tokens=3, cache_creation_input_tokens=20, cache_read_input_tokens=100, output_tokens=5)
        rows = [
            {"uuid": "a", "timestamp": "2026-09-23T01:00:00Z", "message": {"id": "m1", "usage": usage}},
            {"uuid": "b", "timestamp": "2026-09-23T01:00:01Z", "message": {"id": "m1", "usage": {**usage, "output_tokens": 9}}},
            {"uuid": "c", "timestamp": "2026-09-23T01:00:02Z", "message": {"id": "m2", "usage": usage}},
        ]
        raw = "\n".join(json.dumps(row) for row in [rows[0], *rows]).encode()
        result = measure(raw, instant("2026-09-23T10:00:01+09:00"))
        self.assertEqual(result["api_messages_with_usage"], 1)
        self.assertEqual(result["observed_usage"]["output_tokens"], 9)
        self.assertEqual(result["cumulative_input_tokens"], 123)
        self.assertEqual(result["peak_input_tokens"], 123)
        self.assertEqual(result["omitted_rows"], {"duplicate_row": 1, "after_cutoff": 1})

    def test_tools_match_by_id_and_attachments_do_not_duplicate_handbacks(self):
        rows = [
            {"message": {"content": [{"type": "tool_result", "tool_use_id": "b", "content": "日本語"}]}},
            {"message": {"content": [{"type": "tool_use", "id": "a", "name": "Write", "input": {}},
                                     {"type": "tool_use", "id": "b", "name": "Bash", "input": {}}]}},
            {"type": "attachment", "attachment": {"prompt": "[Subagent hand-back] done"}},
            {"message": {"content": "[Subagent hand-back] done"}},
            {"message": {"id": "incomplete", "usage": {"input_tokens": 1}}},
        ]
        result = measure("\n".join(json.dumps(row) for row in rows).encode())
        self.assertEqual(result["tools"]["Bash"]["output_chars"], 3)
        self.assertEqual(result["tools"]["Write"]["output_chars"], 0)
        self.assertEqual(result["delivered_handbacks"]["count"], 1)
        self.assertEqual(result["messages_missing_usage_field"]["cache_read_input_tokens"], 1)
        self.assertIsNone(result["peak_input_tokens"])


if __name__ == "__main__":
    unittest.main()
