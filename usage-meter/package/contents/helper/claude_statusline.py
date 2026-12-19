#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Claude Code status-line command that shares plan limits with Usage Meter.

Claude Code passes session data to its status-line command on stdin. For
Pro, Max and Ultra subscriptions that includes `rate_limits`: the share of the
5-hour and 7-day windows already used and when each resets. This script copies
only those numbers to $XDG_RUNTIME_DIR/usage-meter/limits-claude.json (0600)
and prints a one-line summary for the status line. It reads its own files in
that folder and nothing else, sends nothing anywhere and never sees a token.

Several sessions can be open at once. Claude Code's documentation says
`rate_limits` appears only after a session's first API response, so each
session is taken to hold what its own last response told it, which can be
older than what another session has reported since. Claude Code also runs
this command again when nothing new has arrived: on a timer, on a mode change,
when a window reaches its reset time. So the meter's file changes only when a
session reports a number that it did not report on its previous run. If
another run holds the lock for a second, this run prints its line and leaves
the files alone.

  limits-claude.json       what the meter reads; the same four keys as before
  claude-statusline.state  the numbers each session last reported
  claude-statusline.lock   held while the two files above are updated

The last two are named so that a search for limits-*.json does not find them.

For the meter: `updated` is when a number last changed, not when this script
last ran. A window stays in the file after its `resets_at` has passed, because
Claude Code stops sending a window that has ended. Compare `resets_at` with
the clock and show such a window as reset.

Enable it yourself in ~/.claude/settings.json:

  "statusLine": {"type": "command", "command": "python3 /path/to/claude_statusline.py"}
"""
import fcntl
import hashlib
import json
import os
import sys
import time

REMEMBERED = 256  # sessions kept in claude-statusline.state


def load(path):
    try:
        with open(path) as f:
            data = json.load(f)
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def save(path, data):
    fd = os.open(path + ".tmp", os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(data, f)
    os.replace(path + ".tmp", path)


def take_lock(directory):
    """Return the locked descriptor, or None if another run holds it for a second.

    Claude Code shows nothing while this command is still running, so it never waits long.
    """
    fd = os.open(os.path.join(directory, "claude-statusline.lock"), os.O_WRONLY | os.O_CREAT, 0o600)
    for _ in range(100):
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return fd
        except OSError:
            time.sleep(0.01)
    os.close(fd)
    return None


def share(directory, session, windows):
    path = os.path.join(directory, "limits-claude.json")
    memory = os.path.join(directory, "claude-statusline.state")
    lock = take_lock(directory)
    if lock is None:
        return
    try:
        seen = {key: entry for key, entry in load(memory).items()
                if isinstance(entry, dict) and isinstance(entry.get("at"), (int, float))
                and isinstance(entry.get("windows"), dict)}
        mine = seen[session]["windows"] if session in seen else {}
        learned = {key: window for key, window in windows.items() if mine.get(key) != window}
        if not learned:
            return
        shared = load(path).get("windows")
        now = time.time()
        save(path, {"tool": "claude", "source": "Claude Code status line (rate_limits)",
                    "updated": now,
                    "windows": dict(shared, **learned) if isinstance(shared, dict) else learned})
        seen[session] = {"at": now, "windows": dict(mine, **windows)}
        for old in sorted(seen, key=lambda key: seen[key]["at"])[:-REMEMBERED]:
            del seen[old]
        save(memory, seen)
    finally:
        os.close(lock)


def main():
    try:
        data = json.load(sys.stdin)
    except ValueError:
        return 0
    limits = data.get("rate_limits")
    windows = {}
    if isinstance(limits, dict):
        for key in ("five_hour", "seven_day"):
            window = limits.get(key)
            if window is None:
                continue
            used = window.get("used_percentage") if isinstance(window, dict) else None
            # Do not turn false into a refill or refresh a partial report.
            if type(used) not in (int, float) or not 0 <= used <= 100:
                windows.clear()
                break
            windows[key] = {"used_percentage": float(used), "resets_at": window.get("resets_at")}
    base = os.environ.get("XDG_RUNTIME_DIR")
    if base and os.path.isdir(base) and windows:
        directory = os.path.join(base, "usage-meter")
        os.makedirs(directory, mode=0o700, exist_ok=True)
        session = hashlib.sha256(str(data.get("session_id")).encode()).hexdigest()[:16]
        share(directory, session, windows)
    parts = []
    if "five_hour" in windows:
        parts.append("5h %d%% left" % round(100 - windows["five_hour"]["used_percentage"]))
    if "seven_day" in windows:
        parts.append("week %d%% left" % round(100 - windows["seven_day"]["used_percentage"]))
    model = (data.get("model") or {}).get("display_name") or ""
    print(" · ".join([p for p in [model] + parts if p]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
