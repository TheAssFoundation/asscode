"""Jobs cut off by the end of the session restart by themselves; jobs the owner stopped do not.

Usage: python3 -I tests/auto_continue.py PATH/TO/asscode
Real supervisors on a private store with fixture steps (no model is called). A supervisor is ended three ways:
SIGTERM (what a logout sends), the owner's stop request, and SIGKILL (a crash).
"""

import json
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

CLI = str(Path(sys.argv[1]).resolve())
STORE = None
LOG = []


def command(*args, data=None):
    result = subprocess.run(
        [CLI, *map(str, args)], input=None if data is None else json.dumps(data),
        text=True, capture_output=True, timeout=20,
    )
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def task(key):
    return next(task for task in command("queue", "list", STORE)["tasks"] if task["key"] == key)


def wait_for(what, predicate, seconds=15):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        value = predicate()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError(f"timed out waiting for: {what}: {command('queue', 'list', STORE)}")


def start():
    process = subprocess.Popen([CLI, "serve", STORE, "2", "--fixtures"])
    wait_for("supervisor online", lambda: command("queue", "list", STORE)["supervisor_online"] or process.poll() is not None)
    assert process.poll() is None
    return process


def say(text):
    LOG.append(text)
    print(text, flush=True)


def shown(key):
    found = task(key)
    return f"{found['state']}: {found['reason']}"


def main():
    global STORE
    with tempfile.TemporaryDirectory(prefix="asscode-auto-continue.") as folder:
        STORE = str(Path(folder) / "store")
        long_step = {"kind": "fixture", "millis": 120_000, "outcome": "pass"}
        # Adding the job first also makes the store.
        command("queue", "add", STORE, data={
            "key": "job", "title": "A long job", "priority": "normal", "resources": [], "after": [],
            "steps": [long_step],
        })
        supervisor = start()
        try:
            wait_for("job running", lambda: task("job")["state"] == "running")

            say("1. SIGTERM to the supervisor while the job runs (a logout)")
            supervisor.send_signal(signal.SIGTERM)
            assert supervisor.wait(timeout=30) == 0
            say("   after: " + shown("job"))
            assert task("job")["state"] == "paused"
            assert task("job")["reason"].startswith("the session ended under this step"), task("job")

            say("2. next supervisor (AssCode opened again)")
            supervisor = start()
            wait_for("job running again", lambda: task("job")["state"] == "running")
            say("   after: " + shown("job"))
            events = command("queue", "events", STORE)
            assert "continued by itself (1 of 3)" in json.dumps(events), events

            say("3. the owner's Stop while it runs")
            command("stop", STORE)
            assert supervisor.wait(timeout=30) == 0
            say("   after: " + shown("job"))
            assert task("job")["reason"] == "supervisor stopped; confirm before retrying", task("job")
            supervisor = start()
            time.sleep(2)
            say("   next supervisor, 2 s later: " + shown("job"))
            assert task("job")["state"] == "paused", "a job the owner stopped stays stopped"

            say("4. the owner presses Resume, then the supervisor is killed (a crash), twice")
            command("queue", "resume", STORE, "job", "owner resume")
            for round_number in (2, 3):
                wait_for("job running", lambda: task("job")["state"] == "running")
                supervisor.kill()
                supervisor.wait()
                supervisor = start()
                wait_for("job continued", lambda: f"({round_number} of 3)" in json.dumps(command("queue", "events", STORE)))
                wait_for("job running", lambda: task("job")["state"] == "running")
                say(f"   after kill and restart: continued ({round_number} of 3), " + shown("job"))

            say("5. cut off a fourth time without a finished step")
            supervisor.kill()
            supervisor.wait()
            supervisor = start()
            wait_for("job waits", lambda: task("job")["reason"].startswith("Cut off again."))
            say("   after: " + shown("job"))
            assert task("job")["state"] == "paused"

            say("6. ordinary work is untouched: a short job runs to review")
            command("queue", "add", STORE, data={
                "key": "short", "title": "A short job", "priority": "normal", "resources": [], "after": [],
                "steps": [{"kind": "fixture", "millis": 15, "outcome": "pass"}],
            })
            wait_for("short job done", lambda: task("short")["state"] == "waiting_review")
            say("   after: " + shown("short"))
            command("queue", "cancel", STORE, "job", "test over")
        finally:
            if supervisor.poll() is None:
                supervisor.terminate()
                supervisor.wait(timeout=30)
    say("PASS: 6 of 6")


if __name__ == "__main__":
    main()
