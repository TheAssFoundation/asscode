"""Kill tests for resuming: a scripted task is killed at random points and resumed; the end state must equal an
uninterrupted run.

Usage: python3 -I tests/resume_kill.py PATH/TO/asscode [RUNS] [SEED]

The task: a build (sandbox), a file edit that is not safe to apply twice, a commit and one request to an outside
service (a counter on loopback, started here). A stand-in for the model drives AssCode's real tool server
(`asscode _mcp-candidate`, the same server every model gets) over MCP. "Killing the harness" is SIGKILL to the
stand-in and the tool server together, as a crash does. On resume the stand-in does only what AssCode's journal
tells it (`asscode journal`): finished and landed calls are skipped, repeatable ones run again, not-landed ones
are done again, and an unknown outcome is repeated only where the service takes the action id as an idempotency
key; without that it stops and asks.
"""

import hashlib
import http.server
import json
import os
import random
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

CLI = str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else ""
MESSAGE = "Add beta (task T1)"


# ---------------------------------------------------------------- the outside service

class Service(http.server.ThreadingHTTPServer):
    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.lock = threading.Lock()
        self.reset()

    def reset(self):
        with self.lock:
            self.raw = 0          # requests received
            self.charges = 0      # charges made (a repeated key charges once)
            self.keys = set()


class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        server = self.server
        if self.headers.get("Host") != f"127.0.0.1:{server.server_address[1]}" or self.headers.get("Origin"):
            self.send_error(403)
            return
        key = self.headers.get("Idempotency-Key")
        with server.lock:
            server.raw += 1
            if self.path == "/charge" and key:
                if key not in server.keys:
                    server.keys.add(key)
                    server.charges += 1
            else:
                server.charges += 1   # /plain, or no key: every request charges
        time.sleep(0.12)              # the answer takes a moment, like a real service
        body = b'{"charged":true}'
        try:
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except OSError:
            pass                      # the caller was killed

    def log_message(self, *_):
        pass


# ---------------------------------------------------------------- one attempt (child process)

class Tools:
    """A minimal MCP client on the tool server's standard input and output."""

    def __init__(self, config):
        self.server = subprocess.Popen([CLI, "_mcp-candidate", config], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.number = 0
        self.request("initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                                    "clientInfo": {"name": "resume-kill", "version": "1"}})
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def send(self, message):
        self.server.stdin.write((json.dumps(message) + "\n").encode())
        self.server.stdin.flush()

    def request(self, method, params):
        self.number += 1
        self.send({"jsonrpc": "2.0", "id": self.number, "method": method, "params": params})
        while True:
            line = self.server.stdout.readline()
            if not line:
                raise RuntimeError("the tool server went away")
            reply = json.loads(line)
            if reply.get("id") == self.number:
                if "error" in reply:
                    raise RuntimeError(reply["error"])
                return reply["result"]

    def call(self, name, arguments):
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        text = "\n".join(block.get("text", "") for block in result.get("content", []))
        return (not result.get("isError", False)), text


def steps(port, keyed):
    request = (f'curl -s -X POST -H "Idempotency-Key: $ASSCODE_ACTION_ID" http://127.0.0.1:{port}/charge' if keyed
               else f"curl -s -X POST http://127.0.0.1:{port}/plain")
    return [
        ("build", "bash", {"command": "mkdir -p build && cc -o build/app main.c && sleep 0.15"}),
        ("edit", "edit_file", {"path": "notes.txt", "old_text": "alpha", "new_text": "alpha\nbeta"}),
        ("commit", "bash", {"command": f'git add notes.txt && git commit -q -m "{MESSAGE}"', "desktop": True}),
        ("request", "bash", {"command": request, "desktop": True}),
        ("finish", "write_file", {"path": "done.txt", "content": "finished\n"}),
    ]


def same_call(entry, tool, arguments):
    if entry["tool"] != tool:
        return False
    key = "command" if tool == "bash" else "path"
    return entry["args"].get(key) == arguments.get(key)


def attempt(base, number, port, keyed):
    """Do the task, or what is left of it according to the journals of the earlier attempts."""
    base = Path(base)
    turns = base / "store/chats/kill/turns"
    turns.mkdir(parents=True, exist_ok=True)
    earlier = sorted((d for d in turns.iterdir() if d.name.isdigit() and int(d.name) < number), key=lambda d: int(d.name))
    history = []
    if earlier:
        found = subprocess.run([CLI, "journal", *map(str, earlier)], capture_output=True, text=True, check=True)
        for run in json.loads(found.stdout)["runs"]:
            history.extend(run["calls"])
    turn = turns / str(number)
    turn.mkdir(parents=True)
    config = turn / "mcp-job.json"
    config.write_text(json.dumps({"local": False, "policy": str(base / "policy.toml"), "store": str(base / "store"),
                                  "audit": str(turn / "tools.jsonl"), "tools": ["bash", "edit_file", "write_file"]}))
    began = time.monotonic()
    tools = Tools(str(config))
    log = []
    for name, tool, arguments in steps(port, keyed):
        last = next((entry for entry in reversed(history) if same_call(entry, tool, arguments)), None)
        if last is None:
            decision = "first time"
        elif last["done"] == "ok":
            decision = "skip: finished"
        elif last["done"]:
            decision = "again: it had failed"
        elif last["class"] == "repeatable":
            decision = "again: repeatable"
        else:
            landing = last["landing"]
            if landing["state"] == "landed":
                decision = "skip: landed"
            elif landing["state"] == "not_landed":
                decision = "again: not landed"
                lock = [word for word in landing["detail"].split() if word.endswith("index.lock:")]
                if lock:
                    tools.call("bash", {"command": f"rm -f {lock[0].rstrip(':')}", "desktop": True})
            elif name == "request" and keyed:
                decision = "again: outcome unknown, the service takes the same action id"
            else:
                decision = "stop: outcome unknown, ask the owner"
        log.append(f"{name}: {decision} @{time.monotonic() - began:.3f}")
        (turn / "decisions.txt").write_text("\n".join(log) + "\n")
        if decision.startswith("stop"):
            (base / "needs-owner").write_text(name)
            return
        if decision.startswith("skip"):
            continue
        ok, text = tools.call(tool, arguments)
        if not ok:
            raise RuntimeError(f"{name} failed: {text[:600]}")
    (base / "finished").write_text("yes")


# ---------------------------------------------------------------- the orchestrator

def git(repo, *args):
    env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}
    return subprocess.run(["git", *args], cwd=repo, env=env, capture_output=True, text=True, check=True).stdout


def prepare(base):
    workspace = base / "ws"
    workspace.mkdir()
    (workspace / "main.c").write_text('#include <stdio.h>\nint main(void) { puts("built"); return 0; }\n')
    (workspace / "notes.txt").write_text("alpha\n")
    git(workspace, "init", "-q", "-b", "main")
    git(workspace, "config", "user.email", "kill-test@example.invalid")
    git(workspace, "config", "user.name", "Kill Test")
    git(workspace, "add", "main.c", "notes.txt")
    git(workspace, "commit", "-q", "-m", "Start")
    store = base / "store"
    store.mkdir(mode=0o700)
    (store / "settings.json").write_text(json.dumps({"desktop": True}))
    (base / "policy.toml").write_text(f'version = 1\nworkspace = {json.dumps(str(workspace))}\nprotected = []\n[commands]\n')


def end_state(base, service):
    workspace = base / "ws"
    sha = lambda path: hashlib.sha256(path.read_bytes()).hexdigest() if path.exists() else None
    return {
        "notes.txt": (workspace / "notes.txt").read_text(),
        "done.txt": (workspace / "done.txt").read_text() if (workspace / "done.txt").exists() else None,
        "build/app": sha(workspace / "build/app"),
        "commits": git(workspace, "log", "--format=%s").splitlines(),
        "tracked files changed": git(workspace, "status", "--porcelain", "--untracked-files=no").strip(),
        "leftover temporary files": sorted(p.name for p in workspace.iterdir() if p.name.startswith(".asscode-write-")),
        "charges": service.charges,
    }


def run_task(service, keyed, kills):
    """One task from start to end. `kills` are the delays (seconds into an attempt) after which that attempt is
    killed; attempts beyond the list run to their end. Returns (end state, requests received, attempts, log)."""
    service.reset()
    with tempfile.TemporaryDirectory(prefix="asscode-kill.", dir="/tmp/opencode") as folder:
        base = Path(folder)
        prepare(base)
        port = service.server_address[1]
        log = []
        for number in range(1, 12):
            child = subprocess.Popen([sys.executable, "-I", __file__, "--attempt", CLI, str(base), str(number), str(port),
                                      "1" if keyed else "0"], start_new_session=True, stderr=subprocess.PIPE)
            delay = kills[number - 1] if number <= len(kills) else None
            began = time.monotonic()
            try:
                child.wait(timeout=delay if delay is not None else 120)
                delay = None   # it ended before the kill was due
                error = child.stderr.read().decode()
                if child.returncode != 0:
                    raise AssertionError(f"attempt {number} failed:\n{error}\n{log}")
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)   # the stand-in model and the tool server, at once
                child.wait()
            decisions = base / f"store/chats/kill/turns/{number}/decisions.txt"
            log.append((delay, decisions.read_text().split("\n") if decisions.exists() else [], time.monotonic() - began))
            if (base / "finished").exists() or (base / "needs-owner").exists():
                break
        else:
            raise AssertionError(f"never finished: {log}")
        time.sleep(0.4)   # a killed command's group is asked to end; let it
        state = end_state(base, service)
        state["asked the owner about"] = (base / "needs-owner").read_text() if (base / "needs-owner").exists() else None
        return state, service.raw, number, log


def main():
    runs = int(sys.argv[2]) if len(sys.argv) > 2 else 30
    seed = int(sys.argv[3]) if len(sys.argv) > 3 else int(time.time())
    rng = random.Random(seed)
    os.makedirs("/tmp/opencode", exist_ok=True)
    service = Service()
    threading.Thread(target=service.serve_forever, daemon=True).start()

    run_task(service, True, [])   # once to warm the caches, so the timings below are the usual ones
    reference, raw, attempts, log = run_task(service, True, [])
    whole = log[0][2]
    at = {line.split(":")[0]: float(line.rsplit("@", 1)[1]) for line in log[0][1] if "@" in line}
    assert attempts == 1 and raw == 1 and reference["charges"] == 1, (reference, raw)
    assert reference["notes.txt"] == "alpha\nbeta\n" and reference["commits"] == [MESSAGE, "Start"], reference
    print(f"seed {seed}; uninterrupted run: {whole:.2f} s, 1 attempt, 1 request; steps begin at {at}")
    print("reference end state:", json.dumps(reference))

    failures = 0
    real_kills = 0
    print(f"\nA. {runs} runs, each killed at one to three random points (the service takes the action id)")
    resent = 0
    for run in range(1, runs + 1):
        kills = [rng.uniform(0.02, whole) for _ in range(rng.choice([1, 1, 2, 3]))]
        state, raw, attempts, log = run_task(service, True, kills)
        same = all(state[key] == value for key, value in reference.items()) and state["asked the owner about"] is None
        resent += raw > 1
        real_kills += sum(1 for delay, _, _ in log if delay is not None)
        print(f"  run {run:2}: kills at {', '.join(f'{k:.2f}s' for k in kills)}; {attempts} attempts; "
              f"requests received {raw}, charges {state['charges']}; commits {len(state['commits']) - 1}; "
              f"{'SAME as uninterrupted' if same else 'DIFFERENT'}")
        for delay, lines, _ in log:
            if delay is not None:
                where = next((line for line in reversed(lines) if line), "before the first step")
                print(f"           killed at {delay:.2f}s, last decision: {where}")
        if not same:
            failures += 1
            print("           ", json.dumps(state))
            print("           ", log)
    print(f"  requests that were sent again with the same id and counted once: {resent} of {runs} runs")

    print("\nC. 20 runs killed between the start of the edit and the start of the request (edit and commit)")
    for run in range(1, 21):
        kills = [rng.uniform(at["edit"] - 0.015, at["request"] + 0.02)]
        state, raw, attempts, log = run_task(service, True, kills)
        real_kills += sum(1 for delay, _, _ in log if delay is not None)
        same = all(state[key] == value for key, value in reference.items()) and state["asked the owner about"] is None
        where = next((line for line in reversed(log[0][1]) if line), "before the first step")
        after = "; ".join(line.split(" @")[0] for line in log[1][1] if line) if len(log) > 1 else "not killed"
        print(f"  run {run:2}: kill at {kills[0]:.3f}s, last decision: {where}; on resume: {after}; "
              f"commits {len(state['commits']) - 1}; {'SAME as uninterrupted' if same else 'DIFFERENT'}")
        if not same:
            failures += 1
            print("           ", json.dumps(state), log)

    print("\nB. 10 runs killed around the request, service WITHOUT duplicate protection (no key sent)")
    asked = 0
    for run in range(1, 11):
        kills = [rng.uniform(at["request"] - 0.02, at["finish"] + 0.02)]
        state, raw, attempts, log = run_task(service, False, kills)
        real_kills += sum(1 for delay, _, _ in log if delay is not None)
        fine = state["charges"] <= 1 and raw <= 1 and len(state["commits"]) == 2 and state["notes.txt"] == "alpha\nbeta\n"
        fine = fine and (state["asked the owner about"] in (None, "request"))
        if state["asked the owner about"] is None:
            fine = fine and state["charges"] == 1 and state["done.txt"] == "finished\n"
        asked += state["asked the owner about"] == "request"
        print(f"  run {run:2}: kill at {kills[0]:.2f}s; requests received {raw}, charges {state['charges']}; "
              f"{'stopped and asked the owner' if state['asked the owner about'] else 'finished'}; {'ok' if fine else 'WRONG'}")
        if not fine:
            failures += 1
            print("           ", json.dumps(state), log)
    print(f"  stopped and asked instead of sending again: {asked} of 10")

    enough = real_kills >= 20
    print(f"\n{'PASS' if failures == 0 and enough else 'FAIL'}: {failures} wrong end state(s) in {runs + 30} runs, "
          f"{real_kills} kills that hit a running attempt (20 or more wanted)")
    sys.exit(0 if failures == 0 and enough else 1)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--attempt":
        CLI = sys.argv[2]
        attempt(sys.argv[3], int(sys.argv[4]), int(sys.argv[5]), sys.argv[6] == "1")
    else:
        main()
