#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for claude_statusline.py. Run: python3 -m unittest -v test_claude_statusline

Every test runs the real script as Claude Code does: JSON on stdin, a private
runtime folder in the environment, one line on stdout. Nothing is mocked.
Set STATUSLINE=/path/to/script to test another copy.
"""
import fcntl
import glob
import json
import os
import stat
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.environ.get("STATUSLINE") or os.path.join(HERE, "..", "package", "contents", "helper", "claude_statusline.py")

FIVE_END = 1797700000        # end of one 5-hour window
NEXT_FIVE_END = 1797718000   # end of the 5-hour window after it
WEEK_END = 1798200000        # end of the 7-day window


def payload(session, five=None, seven=None, model="Fable"):
    """The documented status line input, with the given (used, resets_at) pairs."""
    data = {
        "cwd": "/home/gamer/project",
        "session_id": session,
        "session_name": "meter",
        "prompt_id": "550e8400-e29b-41d4-a716-446655440000",
        "transcript_path": "/home/gamer/.claude/projects/p/%s.jsonl" % session,
        "model": {"id": "claude-fable-5-2", "display_name": model},
        "workspace": {"current_dir": "/home/gamer/project",
                      "project_dir": "/home/gamer/project", "added_dirs": []},
        "version": "2.1.353",
        "output_style": {"name": "default"},
        "cost": {"total_cost_usd": 0.01234, "total_duration_ms": 45000,
                 "total_api_duration_ms": 2300, "total_lines_added": 156,
                 "total_lines_removed": 23},
        "context_window": {"total_input_tokens": 15500, "total_output_tokens": 1200,
                           "context_window_size": 200000, "used_percentage": 8,
                           "remaining_percentage": 92,
                           "current_usage": {"input_tokens": 8500, "output_tokens": 1200,
                                             "cache_creation_input_tokens": 5000,
                                             "cache_read_input_tokens": 2000}},
        "exceeds_200k_tokens": False,
        "fast_mode": False,
        "effort": {"level": "high"},
        "thinking": {"enabled": True},
    }
    limits = {}
    if five is not None:
        limits["five_hour"] = {"used_percentage": five[0], "resets_at": five[1]}
    if seven is not None:
        limits["seven_day"] = {"used_percentage": seven[0], "resets_at": seven[1]}
    if limits:
        data["rate_limits"] = limits
    return json.dumps(data)


def run(text, runtime):
    env = {"PATH": os.environ.get("PATH", "")}
    if runtime:
        env["XDG_RUNTIME_DIR"] = runtime
    return subprocess.run([sys.executable, SCRIPT], input=text, env=env,
                          capture_output=True, text=True, timeout=20)


def start_together(texts, runtime):
    """Run one copy per text at the same moment; return (code, stderr) for each."""
    env = {"PATH": os.environ.get("PATH", ""), "XDG_RUNTIME_DIR": runtime}
    procs = [subprocess.Popen([sys.executable, SCRIPT], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              env=env, text=True) for _ in texts]
    time.sleep(0.25)             # every copy is now waiting for its input
    for proc, text in zip(procs, texts):
        proc.stdin.write(text)
    for proc in procs:
        proc.stdin.close()       # release them as close together as possible
    out = []
    for proc in procs:
        proc.wait(timeout=20)
        out.append((proc.returncode, proc.stderr.read()))
        proc.stdout.close()
        proc.stderr.close()
    return out


class Case(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.runtime = self.tmp.name
        self.folder = os.path.join(self.runtime, "usage-meter")
        self.path = os.path.join(self.folder, "limits-claude.json")

    def feed(self, *args, **kwargs):
        result = run(payload(*args, **kwargs), self.runtime)
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        return result.stdout

    def meter_file(self):
        with open(self.path) as f:
            return json.load(f)

    def raw(self):
        with open(self.path, "rb") as f:
            return f.read()


class WhatTheMeterReads(Case):
    def test_invalid_share_does_not_print_a_refill_or_publish_a_partial_update(self):
        self.feed("a", five=(30, FIVE_END), seven=(99, WEEK_END))
        before = self.raw()
        for bad in (False, True, -1, 101, "0", float("nan")):
            with self.subTest(used=bad):
                result = run(payload("a", five=(40, FIVE_END), seven=(bad, WEEK_END)), self.runtime)
                self.assertEqual(result.stdout.strip(), "Fable")
                self.assertEqual(self.raw(), before)

    def test_prints_model_and_share_left(self):
        line = self.feed("a", five=(23.5, FIVE_END), seven=(41.2, WEEK_END))
        self.assertEqual(line, "Fable · 5h 76% left · week 59% left\n")

    def test_writes_both_windows_in_the_same_four_keys(self):
        before = time.time()
        self.feed("a", five=(23.5, FIVE_END), seven=(41.2, WEEK_END))
        after = time.time()
        data = self.meter_file()
        self.assertEqual(sorted(data), ["source", "tool", "updated", "windows"])
        self.assertEqual(data["tool"], "claude")
        self.assertEqual(data["windows"], {
            "five_hour": {"used_percentage": 23.5, "resets_at": FIVE_END},
            "seven_day": {"used_percentage": 41.2, "resets_at": WEEK_END}})
        self.assertTrue(before <= data["updated"] <= after, data["updated"])

    def test_file_and_folder_are_private(self):
        self.feed("a", five=(23.5, FIVE_END))
        self.assertEqual(stat.S_IMODE(os.stat(self.folder).st_mode), 0o700)
        for name in os.listdir(self.folder):
            mode = stat.S_IMODE(os.stat(os.path.join(self.folder, name)).st_mode)
            self.assertEqual(mode, 0o600, name)

    def test_a_search_for_limits_files_finds_only_the_meters_file(self):
        self.feed("a", five=(23.5, FIVE_END))
        self.feed("b", five=(24, FIVE_END))
        self.assertEqual(glob.glob(os.path.join(self.folder, "limits-*")), [self.path])
        self.assertEqual(glob.glob(os.path.join(self.folder, "*.json")), [self.path])

    def test_payload_without_limits_leaves_file_untouched(self):
        self.feed("a", five=(23.5, FIVE_END))
        kept = self.raw()
        self.assertEqual(self.feed("a"), "Fable\n")
        self.assertEqual(self.raw(), kept)

    def test_malformed_input_prints_nothing_and_succeeds(self):
        result = run("not json", self.runtime)
        self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "", ""))
        self.assertFalse(os.path.exists(self.folder))

    def test_without_runtime_folder_still_prints(self):
        result = run(payload("a", five=(23.5, FIVE_END)), None)
        self.assertEqual((result.returncode, result.stdout, result.stderr),
                         (0, "Fable · 5h 76% left\n", ""))


class SeveralSessions(Case):
    def test_newer_reading_from_another_session_wins(self):
        self.feed("a", five=(40, FIVE_END))
        self.feed("b", five=(48, FIVE_END))
        self.assertEqual(self.meter_file()["windows"]["five_hour"]["used_percentage"], 48.0)

    def test_idle_session_run_again_does_not_roll_numbers_back(self):
        self.feed("a", five=(40, FIVE_END))
        self.feed("b", five=(48, FIVE_END))
        self.feed("a", five=(40, FIVE_END))      # a has had no new response
        self.assertEqual(self.meter_file()["windows"]["five_hour"]["used_percentage"], 48.0)

    def test_run_with_no_new_numbers_keeps_the_timestamp(self):
        self.feed("a", five=(40, FIVE_END), seven=(41.2, WEEK_END))
        kept = self.raw()
        self.feed("a", five=(40, FIVE_END), seven=(41.2, WEEK_END))
        self.assertEqual(self.raw(), kept)

    def test_lower_number_a_session_has_just_learned_wins(self):
        # A raised limit lowers the share used inside the same window.
        self.feed("a", five=(48, FIVE_END))
        self.feed("b", five=(48, FIVE_END))
        self.feed("b", five=(24, FIVE_END))
        self.assertEqual(self.meter_file()["windows"]["five_hour"]["used_percentage"], 24.0)

    def test_next_window_replaces_the_one_that_ended(self):
        self.feed("a", five=(90, FIVE_END))
        self.feed("a", five=(2, NEXT_FIVE_END))
        self.assertEqual(self.meter_file()["windows"]["five_hour"],
                         {"used_percentage": 2.0, "resets_at": NEXT_FIVE_END})

    def test_window_absent_for_one_run_then_back_unchanged_does_not_roll_back(self):
        self.feed("a", five=(40, FIVE_END), seven=(41.2, WEEK_END))
        self.feed("b", five=(48, FIVE_END))
        self.feed("a", seven=(41.5, WEEK_END))   # a's 5-hour window is absent this once
        self.feed("a", five=(40, FIVE_END), seven=(41.5, WEEK_END))
        self.assertEqual(self.meter_file()["windows"]["five_hour"]["used_percentage"], 48.0)

    def test_unreadable_files_left_in_the_folder_are_replaced(self):
        # The earlier version of this script could leave a half-written file behind.
        self.feed("a", five=(40, FIVE_END))
        for name in os.listdir(self.folder):
            with open(os.path.join(self.folder, name), "wb") as f:
                f.write(b'{"tool": "claude", "windows": {"five_ho')
        self.feed("a", five=(41, FIVE_END))
        self.assertEqual(self.meter_file()["windows"],
                         {"five_hour": {"used_percentage": 41.0, "resets_at": FIVE_END}})

    def test_window_dropped_after_its_reset_stays_in_the_file(self):
        # Claude Code stops sending a window once its reset time has passed.
        self.feed("a", five=(48, FIVE_END), seven=(41.2, WEEK_END))
        self.feed("a", seven=(45, WEEK_END))
        self.assertEqual(self.meter_file()["windows"], {
            "five_hour": {"used_percentage": 48.0, "resets_at": FIVE_END},
            "seven_day": {"used_percentage": 45.0, "resets_at": WEEK_END}})


class SessionsFiringTogether(Case):
    ROUNDS = 12
    SHARES = (3, 10.25, 7, 12.125, 5, 11.5, 9, 17.0625)   # lengths differ on purpose

    def test_every_run_succeeds_and_the_file_always_parses(self):
        for number in range(self.ROUNDS):
            texts = [payload("s%d-%d" % (number, i), five=(share, FIVE_END))
                     for i, share in enumerate(self.SHARES)]
            results = start_together(texts, self.runtime)
            self.assertEqual(results, [(0, "")] * len(texts), "round %d" % number)
            shown = self.meter_file()["windows"]["five_hour"]["used_percentage"]
            self.assertIn(shown, [float(s) for s in self.SHARES], "round %d" % number)

    def test_no_session_is_forgotten_when_they_fire_together(self):
        for number in range(self.ROUNDS // 2):
            texts = [payload("t%d-%d" % (number, i), five=(share, FIVE_END))
                     for i, share in enumerate(self.SHARES)]
            start_together(texts, self.runtime)
            kept = self.raw()
            for text in texts:           # the same sessions again, nothing new
                run(text, self.runtime)
            self.assertEqual(self.raw(), kept, "round %d" % number)


class LockHeldElsewhere(Case):
    def test_status_line_still_prints_and_does_not_hang(self):
        # Claude Code shows nothing while the command is still running.
        self.feed("a", five=(40, FIVE_END))
        kept = self.raw()
        held = [os.open(os.path.join(self.folder, name), os.O_RDONLY)
                for name in os.listdir(self.folder)]
        self.addCleanup(lambda: [os.close(fd) for fd in held])
        for fd in held:
            fcntl.flock(fd, fcntl.LOCK_EX)
        result = subprocess.run(
            [sys.executable, SCRIPT], input=payload("a", five=(41, FIVE_END)),
            env={"PATH": os.environ.get("PATH", ""), "XDG_RUNTIME_DIR": self.runtime},
            capture_output=True, text=True, timeout=6)
        self.assertEqual((result.returncode, result.stdout, result.stderr),
                         (0, "Fable · 5h 59% left\n", ""))
        self.assertEqual(self.raw(), kept)


class ManySessions(Case):
    def test_what_it_remembers_about_sessions_stops_growing(self):
        def folder_bytes():
            return sum(os.path.getsize(os.path.join(self.folder, name))
                       for name in os.listdir(self.folder))
        for number in range(256):
            self.feed("m%03d" % number, five=(40, FIVE_END))
        at_256 = folder_bytes()
        for number in range(256, 270):
            self.feed("m%03d" % number, five=(40, FIVE_END))
        self.assertLess(folder_bytes(), at_256 + 500)


if __name__ == "__main__":
    unittest.main()
