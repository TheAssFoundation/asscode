# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the meter through Codex's stdio protocol without a login or network."""
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from test_read_limits import helper


def week(used):
    return {"usedPercent": used, "windowDurationMins": 10080}


class CodexLimits(unittest.TestCase):
    def setUp(self):
        runtime = self.enterContext(tempfile.TemporaryDirectory())
        self.enterContext(patch.dict(os.environ, XDG_RUNTIME_DIR=runtime))
        self.directory = Path(runtime) / "usage-meter"
        self.directory.mkdir()
        self.ai = helper.Ai(["codex"], 5, True)
        self.meter = self.ai.codex
        self.meter.binary = "codex"
        # Drive refreshes synchronously. Never start a real background query.
        self.enterContext(patch.object(self.meter, "poll"))

    def refresh(self, **limits):
        replies = [{}, {"account": {"type": "chatgpt"}}, limits, {}]
        stdout = io.StringIO("".join(json.dumps({"id": i, "result": result}) + "\n"
                                     for i, result in enumerate(replies)))
        with patch.object(helper.subprocess, "Popen") as start, \
                patch.object(helper.select, "select", return_value=([stdout], [], [])):
            start.return_value.stdout = stdout
            self.meter._query()
            requests = [json.loads(call.args[0])["method"] for call in start.return_value.stdin.write.call_args_list]
            self.assertEqual(requests, ["initialize", "initialized", "account/read",
                                        "account/rateLimits/read", "account/usage/read"])
        return self.ai._limits(helper.time.time())

    def codex(self, report):
        # A reading has windows; a row without them only says why ChatGPT is unavailable.
        return [t for t in report["tools"] if t["key"] == "codex" and t["windows"]]

    def test_unavailable_codex_keeps_a_row_with_the_reason(self):
        ai = helper.Ai(["codex"], 5, True)
        ai.codex.binary = None
        ai.codex.error = "the Codex CLI is not installed"
        row, = [t for t in ai._limits(helper.time.time())["tools"] if t["key"] == "codex"]
        self.assertEqual((row["windows"], row["error"]), ([], "the Codex CLI is not installed"))

    def test_week_only_and_real_refill(self):
        for used, left in ((99, 1), (0, 100), (12.5, 87.5), (100, 0)):
            with self.subTest(used=used):
                row, = self.codex(self.refresh(rateLimits={"primary": None, "secondary": week(used)}))
                window, = row["windows"]
                self.assertEqual((window["key"], window["remaining"]), ("seven_day", left))
                self.assertFalse(row["error"])

    def test_invalid_percentage_rejects_entire_response(self):
        for bad in (False, True, -1, 101, 100.01, "0", None, [], {}, float("nan"), float("inf"), -float("inf")):
            with self.subTest(used=bad):
                report = self.refresh(rateLimits={"primary": {"usedPercent": 20, "windowDurationMins": 300},
                                                  "secondary": week(bad)})
                self.assertFalse(self.codex(report))
                self.assertIn("usedPercent", report["why"])

    def test_multiple_buckets_are_atomic(self):
        buckets = {"general": {"primary": week(25)}, "other": {"secondary": week(90)}}
        row, = self.codex(self.refresh(rateLimitsByLimitId=buckets))
        self.assertEqual([w["remaining"] for w in row["windows"]], [75, 10])
        for bad in ({"secondary": {}}, {"secondary": False}, "bad bucket"):
            with self.subTest(bucket=bad):
                buckets["other"] = bad
                self.assertFalse(self.codex(self.refresh(rateLimitsByLimitId=buckets)))

    def test_empty_or_malformed_report_invalidates_previous_reading(self):
        for report in ({}, {"rateLimits": {"primary": None}}, {"rateLimitsByLimitId": [1]}):
            with self.subTest(report=report):
                self.assertTrue(self.codex(self.refresh(rateLimits={"primary": week(10)})))
                unavailable = self.refresh(**report)
                self.assertFalse(self.codex(unavailable))
                self.assertIn("ChatGPT", unavailable["why"])

    def test_transport_failure_keeps_original_age_and_stale_deadline(self):
        row, = self.codex(self.refresh(rateLimits={"primary": week(10)}))
        with patch.object(helper.subprocess, "Popen", side_effect=OSError("offline")):
            self.meter._query()
        self.assertEqual(self.meter.entry(row["updated"] + 1)["updated"], row["updated"])
        self.assertTrue(self.meter.entry(row["updated"] + 3 * self.meter.INTERVAL)["stale"])

    def test_bad_refresh_cannot_reuse_good_cache_or_file_then_recovers(self):
        cached = {"tool": "codex", "windows": {"seven_day": {"used_percentage": 0}}}
        (self.directory / "limits-codex.json").write_text(json.dumps(cached))
        self.assertTrue(self.codex(helper.read_limits(helper.time.time())))
        self.assertTrue(self.codex(self.refresh(rateLimits={"primary": week(99)})))
        report = self.refresh(rateLimits={"primary": week(False)})
        self.assertFalse(self.codex(report))
        self.assertIn("usedPercent", report["why"])
        self.assertIsNone(self.meter.entry(helper.time.time()))
        self.assertEqual(self.meter.failures, 1)
        row, = self.codex(self.refresh(rateLimits={"primary": week(98)}))
        self.assertEqual(row["windows"][0]["remaining"], 2)
        self.assertEqual(self.meter.failures, 0)

    def test_file_cannot_coerce_invalid_percentages(self):
        for bad in (False, True, "0", -1, 101, float("nan")):
            with self.subTest(used=bad):
                cached = {"tool": "codex", "windows": {"five_hour": {"used_percentage": 15},
                                                        "seven_day": {"used_percentage": bad}}}
                (self.directory / "limits-codex.json").write_text(json.dumps(cached))
                self.assertFalse(self.codex(helper.read_limits(helper.time.time())))
