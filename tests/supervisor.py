"""Verify durable scheduling and exercise the installed intern guard with mock Ollama."""

import fcntl
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer


MODEL = "qwen3.5:4b"
STORE = Path("/work/queue")


class Ollama(BaseHTTPRequestHandler):
    def answer(self, result):
        body = json.dumps(result).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def authorized(self):
        if self.headers.get("Host") == "127.0.0.1:11434" and self.headers.get("Origin") is None:
            return True
        self.send_error(403)
        return False

    def do_GET(self):
        if not self.authorized():
            return
        if self.path == "/api/tags":
            self.answer({"models": [{"name": MODEL, "digest": "a"*64, "size": 1_000_000}]})
        elif self.path == "/api/status":
            self.answer({"cloud":{"disabled":True}})
        elif self.path == "/api/version":
            self.answer({"version":"simulated"})
        elif self.path == "/api/ps":
            self.answer({"models": [{"name": MODEL}] if self.server.resident else []})
        else:
            self.send_error(404)

    def do_POST(self):
        if not self.authorized():
            return
        size = int(self.headers.get("Content-Length", 0))
        if self.path == "/api/show" and 0 < size <= 16384:
            assert json.loads(self.rfile.read(size))["model"] == MODEL+":local"
            self.answer({"capabilities":["completion"]})
            return
        if self.path == "/api/chat" and 0 < size <= 16384:
            self.server.prompts.append(json.loads(self.rfile.read(size))["messages"][0]["content"])
            self.answer({"message": {"content": '{"status":"done","detail":"fixture result"}'}, "done": True, "model": MODEL, "done_reason":"stop"})
            return
        if self.path != "/api/generate" or not 0 < size <= 16384:
            self.send_error(400)
            return
        request = json.loads(self.rfile.read(size))
        if request["keep_alive"] == 0:
            self.server.resident = False
            self.server.unloads += 1
            self.answer({})
        else:
            self.server.calls.append(request)
            self.server.resident = True
            self.answer({"response": '{"kind":"verified-fixture"}'})

    def log_message(self, *_args):
        pass


def command(*args, data=None, success=True):
    result = subprocess.run(
        ["/asscode", *map(str, args)], input=None if data is None else json.dumps(data),
        text=True, capture_output=True, timeout=10,
    )
    assert (result.returncode == 0) == success, result.stderr
    return json.loads(result.stdout if success else result.stderr)


def queue(action, *args, **kwargs):
    return command("queue", action, STORE, *args, **kwargs)


def definition(key, priority="normal", resources=None, after=None, steps=None):
    return {
        "key": key, "title": key, "priority": priority,
        "resources": resources or [], "after": after or [],
        "steps": steps or [fixture()],
    }


def fixture(millis=15, outcome="pass"):
    return {"kind": "fixture", "millis": millis, "outcome": outcome}


def wait_for(predicate):
    end = time.monotonic() + 10
    while time.monotonic() < end:
        value = predicate()
        if value:
            return value
        time.sleep(0.04)
    raise AssertionError(f"timed out: {queue('list')}")


def state(key, expected):
    return next(
        (task for task in queue("list")["tasks"] if task["key"] == key and task["state"] == expected),
        None,
    )


@contextmanager
def service():
    process = subprocess.Popen(["/asscode", "serve", STORE, "2", "--fixtures"])
    try:
        wait_for(lambda: queue("list")["supervisor_online"] or process.poll() is not None)
        assert process.poll() is None
        yield process
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise
            assert process.returncode == 0


def handoff_roundtrip():
    root = Path("/work/handoffs")
    brief = root / "high priority" / "fixture.md"
    brief.parent.mkdir(parents=True)
    brief.write_text("# AssCode fixture\n\nSynthetic handoff for migration.\n")
    evidence = root / "receipt.txt"
    evidence.write_text("Fixture test receipt.\n")

    def ledger(*args):
        subprocess.run(
            ["/handoff", *map(str, args)], env={**os.environ, "HANDOFF_ROOT": str(root)},
            check=True, capture_output=True, timeout=8,
        )

    ledger("claim", brief, "--as", "asscode:test")
    ledger("submit", brief, "--as", "asscode:test", "--summary", "fixture",
           "--evidence", evidence)
    source = root / ".handoffs/ledger.json"
    submitted = source.read_bytes()
    assert command("handoffs", "import", STORE, root) == {"imported": 1}
    before, = command("handoffs", "list", STORE)
    assert before["status"] == "awaiting_verification"
    assert source.read_bytes() == submitted
    capture = command("sessions", "capture", STORE, before["key"], data={
        "info": {"id": "ses_synthetic"}, "messages": [],
    })
    ledger("verify", brief, "--as", "owner", "--result", "pass",
           "--checks", "Verified disposable fixture evidence.")
    approved = source.read_bytes()
    assert command("handoffs", "import", STORE, root) == {"imported": 1}
    after, = command("handoffs", "list", STORE)
    assert after["key"] == before["key"]
    assert after["status"] == "done" and after["archived"] == "Completed/fixture.md"
    linked = command("handoffs", "show", STORE, after["key"])
    assert linked["checkpoints"][0]["checkpoint_id"] == capture["checkpoint_id"]
    assert linked["handoff"]["entry"] == json.loads(approved)["entries"][0]
    assert source.read_bytes() == approved and not brief.exists()
    assert not (STORE / "queue.sqlite3").exists()


def run_tests(server, operator_tools):
    if operator_tools:
        handoff_roundtrip()
    concurrent = definition("first", "high", ["fixture-gpu"], steps=[fixture(900), fixture()])
    with ThreadPoolExecutor(max_workers=6) as pool:
        submitted = list(pool.map(lambda _: queue("add", data=concurrent), range(12)))
    assert sum(item["created"] for item in submitted) == 1
    queue("add", data=definition("needs-gpu", "high", ["fixture-gpu"], steps=[fixture(150)]))
    queue("add", data=definition("unblocks-after-review", "high", after=["first"]))
    queue("add", data=definition("offline-work", "low"))
    queue("add", data=definition("hang", "low", steps=[fixture(120_000)]))
    queue("add", data=definition("no-side-effects", "low", steps=[fixture(10, "fail")]))
    queue("add", data=definition("invalid", after=["unknown"]), success=False)
    assert all(task["key"] != "invalid" for task in queue("list")["tasks"])
    queue("archive", "first", "premature archive", success=False)
    with service() as daemon:
        command("serve", STORE, "2", "--fixtures", success=False)
        wait_for(lambda: state("offline-work", "waiting_review"))
        starts = [event["key"] for event in queue("events") if event["state"] == "starting"]
        assert starts[:2] == ["first", "offline-work"], starts
        wait_for(lambda: state("first", "waiting_review"))
        wait_for(lambda: state("needs-gpu", "waiting_review"))
        assert state("unblocks-after-review", "queued")
        assert len(queue("receipts", "first")) == 2
        queue("revise", "first", "Check the last step again")
        wait_for(lambda: state("first", "waiting_review"))
        assert len(queue("receipts", "first")) == 3
        assert state("unblocks-after-review", "queued")
        assert any(e["key"] == "first" and e["state"] == "needs_revision"
                   and e["reason"] == "Check the last step again" for e in queue("events"))
        queue("approve", "first", "fixture reviewed by test")
        queue("archive", "first", "approved fixture archived")
        wait_for(lambda: state("unblocks-after-review", "waiting_review"))
        wait_for(lambda: state("no-side-effects", "failed"))
        active = wait_for(lambda: state("hang", "running"))
        assert active["worker_pid"] != daemon.pid
        queue("cancel", "hang", "fixture cancelled")
        wait_for(lambda: state("hang", "cancelled"))
        assert not Path(f"/proc/{active['worker_pid']}").exists()

    queue("add", data=definition("interrupted", "high", steps=[fixture(120_000)]))
    with service() as daemon:
        interrupted = wait_for(lambda: state("interrupted", "running"))
        daemon.kill()
        daemon.wait(timeout=5)
        assert state("interrupted", "interrupted")["worker_pid"] is None
        child_status = Path(f"/proc/{interrupted['worker_pid']}/status")
        def child_gone():
            try:
                return any(line.startswith(("State:\tZ", "State:\tX")) for line in child_status.read_text().splitlines())
            except FileNotFoundError:
                return True
        wait_for(child_gone)
    with service():
        # AC-16: a step cut off by a killed supervisor starts again by itself, with a new worker.
        again = wait_for(lambda: state("interrupted", "running"))
        assert again["worker_pid"] != interrupted["worker_pid"]
        assert queue("receipts", "interrupted") == []
        queue("cancel", "interrupted", "fixture cancelled")
        wait_for(lambda: state("interrupted", "cancelled"))

    queue("add", data=definition("graceful-stop", "high", steps=[fixture(120_000)]))
    with service() as daemon:
        wait_for(lambda: state("graceful-stop", "running"))
        assert command("stop", STORE)["shutdown_requested"]
        assert daemon.wait(timeout=8) == 0
    assert not queue("list")["supervisor_online"]
    assert state("graceful-stop", "paused")

    if not operator_tools:
        # Exercise the actual provider prompt after a review, with no external account or model.
        prompt = Path("/work/review-request")
        prompt.write_text("Check this fixture submission")
        server.prompts = []
        step = dict(kind="provider", provider="ollama", model=MODEL, prompt=str(prompt), timeout_secs=20)
        queue("add", data=definition("feedback", steps=[step]))
        with service():
            wait_for(lambda: state("feedback", "waiting_review"))
            queue("revise", "feedback", "Add the missing fixture detail")
            wait_for(lambda: state("feedback", "waiting_review"))
            assert len(server.prompts) == 2
            assert "Add the missing fixture detail" not in server.prompts[0]
            assert all(text in server.prompts[1] for text in (
                "Check this fixture submission", "Add the missing fixture detail", "fixture result", "fresh checks"))
        print(json.dumps({
            "revision_reached_the_provider_with_previous_result": True,
            "concurrent_submissions": 12, "unique_first_task": 1,
            "priority_resource_skip": True, "automatic_next_step": True,
            "approval_gates_dependencies_and_archive": True, "second_supervisor_rejected": True,
            "cancellation_reaps_worker": True, "crash_recovery_continues_by_itself": True,
            "graceful_stop_pauses_running_task": True,
            "operator_tool_checks": "not run in portable mode",
        }, indent=2))
        return

    prompt = Path("/work/prompt")
    schema = Path("/work/schema.json")
    prompt.write_text("Return the fixture kind. This is synthetic test input.")
    schema.write_text(json.dumps({
        "type": "object", "properties": {"kind": {"type": "string"}},
        "required": ["kind"], "additionalProperties": False,
    }))
    queue("add", data=definition("intern-work", steps=[{
        "kind": "intern", "model": MODEL, "category": "fixture", "prompt": str(prompt),
        "schema": str(schema), "timeout_secs": 10,
    }]))
    with open(Path(os.environ["XDG_RUNTIME_DIR"]) / "agent-intern.lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        with service():
            wait_for(lambda: state("intern-work", "blocked"))
            assert not server.calls
            fcntl.flock(lock, fcntl.LOCK_UN)
            queue("resume", "intern-work", "fixture lock released")
            wait_for(lambda: state("intern-work", "waiting_review"))
            receipts = queue("receipts", "intern-work")
            assert receipts[0]["outcome"] == "blocked"
            assert json.loads(Path(receipts[1]["artifact"]).read_text()) == {"kind": "verified-fixture"}
            assert len(server.calls) == server.unloads == 1 and not server.resident
            assert server.calls[0]["format"] == json.loads(schema.read_text())
    print(json.dumps({
        "concurrent_submissions": 12, "unique_first_task": 1,
        "priority_resource_skip": True, "automatic_next_step": True,
        "approval_gates_dependencies_and_archive": True,
        "second_supervisor_rejected": True, "cancellation_reaps_worker": True,
        "crash_recovery_continues_by_itself": True,
        "graceful_stop_pauses_running_task": True,
        "actual_intern_guard_respects_external_lock": True,
        "read_only_ledger_import_preserves_approval_and_session_link": True,
        "mock_ollama_successful_generations": len(server.calls),
        "mock_ollama_unloads": server.unloads, "external_provider_requests": 0,
    }, indent=2))


if __name__ == "__main__":
    portable = "--portable" in sys.argv
    if "--inside" in sys.argv:
        with HTTPServer(("127.0.0.1", 11434), Ollama) as mock:
            mock.resident, mock.calls, mock.unloads = False, [], 0
            thread = threading.Thread(target=mock.serve_forever)
            thread.start()
            try:
                run_tests(mock, not portable)
            finally:
                mock.shutdown()
                thread.join()
    else:
        binary = Path(os.environ.get(
            "ASSCODE_TEST_BINARY", Path(__file__).resolve().parents[1] / "target/debug/asscode",
        )).resolve(strict=True)
        wrapper = Path.home() / ".config/agent-rules/bin/intern"
        ledger = Path.home() / ".config/agent-rules/bin/handoff"
        with tempfile.TemporaryDirectory(prefix="asscode-", dir="/tmp/opencode") as temp:
            shutil.copyfile(__file__, Path(temp) / "test.py")
            Path(temp, "runtime").mkdir(mode=0o700)
            mounts = [] if portable else [
                "--ro-bind", str(wrapper), "/work/.config/agent-rules/bin/intern",
                "--ro-bind", str(ledger), "/handoff",
            ]
            subprocess.run([
                "bwrap", "--unshare-net", "--unshare-pid", "--die-with-parent", "--clearenv",
                "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
                "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
                "--dev", "/dev", "--proc", "/proc", "--bind", temp, "/work", "--tmpfs", "/tmp",
                "--dir", "/sys/class/drm", "--ro-bind", str(binary), "/asscode",
                *mounts,
                "--setenv", "HOME", "/work", "--setenv", "XDG_RUNTIME_DIR", "/work/runtime",
                "--setenv", "PATH", "/usr/bin", "--chdir", "/work",
                "/usr/bin/python3", "/work/test.py", "--inside", *(["--portable"] if portable else []),
            ], check=True, timeout=50)
