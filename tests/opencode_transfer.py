"""Exercise the installed OpenCode with two disposable homes and a scripted provider."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, HTTPServer


MARKER = "fixture-ember-739"
TOOL_MARKER = "fixture-tool-proof-862"
REPLY = "Recorded fixture checkpoint."
FOLLOW_UP = "Recover the fixture checkpoint from history."
RESTORED = "Recovered fixture-ember-739."


class Provider(BaseHTTPRequestHandler):
    def do_POST(self):
        if (
            self.path != "/v1/chat/completions"
            or self.headers.get("Host") != f"127.0.0.1:{self.server.server_port}"
            or self.headers.get("Origin") is not None
        ):
            self.send_error(403)
            return
        size = int(self.headers.get("Content-Length", 0))
        if not 0 < size <= 2_000_000:
            self.send_error(400)
            return
        request = json.loads(self.rfile.read(size))
        messages = request["messages"]
        self.server.requests.append(messages)
        last = json.dumps(messages[-1])
        history = json.dumps(messages[:-1])
        if MARKER in last and messages[-1]["role"] == "user":
            delta = {"role": "assistant", "tool_calls": [{
                "index": 0, "id": "call_fixture_read", "type": "function",
                "function": {"name": "read", "arguments": '{"path":"checkpoint.txt"}'},
            }]}
            finish = "tool_calls"
        else:
            recovered = FOLLOW_UP in last and all(
                item in history for item in (MARKER, REPLY, TOOL_MARKER)
            )
            delta = {"role": "assistant", "content": RESTORED if recovered else REPLY}
            finish = "stop"
        chunks = [{"delta": delta, "finish_reason": None}, {"delta": {}, "finish_reason": finish}]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for chunk in chunks:
            event = {
                "id": "fixture-response",
                "object": "chat.completion.chunk",
                "created": 1,
                "model": request["model"],
                "choices": [{"index": 0, **chunk}],
            }
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")

    def log_message(self, *_args):
        pass


def cli(home, *args, ok=True):
    result = subprocess.run(
        ["/usr/bin/opencode", *args],
        cwd=home / "project",
        env={**os.environ, "HOME": str(home)},
        capture_output=True,
        text=True,
        timeout=20,
    )
    if ok and result.returncode:
        raise RuntimeError(f"{args[0]} failed: {result.stderr.strip()} {result.stdout.strip()}")
    return result


def api(home, method, path, data=None):
    args = [] if data is None else ["--data", json.dumps(data)]
    return json.loads(cli(home, "api", "--standalone", method, path, *args).stdout)["data"]


def archive(export):
    store = "/work/checkpoints"
    handoff_key = "fixture/ASSMAN development.md"

    def forge(*args, data=None, ok=True):
        result = subprocess.run(
            ["/agentforge", "sessions", *args], input=data,
            capture_output=True, timeout=10,
        )
        assert (result.returncode == 0) == ok, result.stderr.decode()
        return json.loads(result.stdout if ok else result.stderr)

    def capture(_):
        return forge("capture", store, handoff_key, data=export)

    with ThreadPoolExecutor(max_workers=4) as workers:
        receipts = list(workers.map(capture, range(8)))
    ids = {item["checkpoint_id"] for item in receipts}
    assert len(ids) == 1 and sum(item["created"] for item in receipts) == 1
    assert all(item["handoff_key"] == handoff_key for item in receipts)
    assert Path(store).stat().st_mode & 0o777 == 0o700
    assert Path(store, "sessions.sqlite3").stat().st_mode & 0o777 == 0o600
    expected = {key: value for key, value in receipts[0].items() if key != "created"}
    assert forge("list", store, handoff_key) == [expected]
    assert forge("list", store, "unrelated-handoff") == []
    invalid = json.loads(export)
    invalid["messages"].append(invalid["messages"][0])
    assert forge("capture", store, handoff_key, data=json.dumps(invalid).encode(), ok=False) == {
        "error": "duplicate message ID in export",
    }
    restored = forge("restore", store, str(ids.pop()))
    assert restored == json.loads(export)
    second = json.loads(export)
    second["info"]["title"] = "Second checkpoint"
    next_receipt = forge("capture", store, handoff_key, data=json.dumps(second).encode())
    assert next_receipt["created"]
    assert [item["checkpoint_id"] for item in forge("list", store, handoff_key)] == [
        next_receipt["checkpoint_id"], expected["checkpoint_id"],
    ]
    assert forge("restore", store, str(expected["checkpoint_id"])) == restored
    return restored


def run_probe(port, requests):
    source, target = Path("/work/source"), Path("/work/target")
    for home in (source, target):
        (home / "project").mkdir(parents=True)
        (home / "project/opencode.json").write_text(json.dumps({
            "model": "fixture/checkpoint",
            "providers": {
                "fixture": {
                    "name": "Scripted fixture",
                    "package": "@opencode/ai/providers/openai-compatible",
                    "settings": {"baseURL": f"http://127.0.0.1:{port}/v1", "timeout": 3000},
                    "models": {"checkpoint": {"name": "Checkpoint", "capabilities": {"tools": True}}},
                },
            },
        }))
    (source / "project/checkpoint.txt").write_text(TOOL_MARKER)
    info = api(source, "post", "/api/session", {"title": "AgentForge migration fixture"})
    session = info["id"]
    run_args = ("run", "--standalone", "--session", session, "--model", "fixture/checkpoint")
    cli(source, *run_args, f"Record this fixture checkpoint: {MARKER}. Read checkpoint.txt first.")
    # A queued instruction is execution state; its deliberate omission is tested separately.
    api(source, "post", f"/api/session/{session}/synthetic", {
        "text": "fixture-pending-do-not-run", "resume": False,
    })
    export_args = ("session", "export", "--standalone", session)
    payload = Path("/work/fixture.json")
    exported = cli(source, *export_args).stdout
    before = archive(exported.encode())
    payload.write_text(json.dumps(before))
    assert before["info"]["id"] == session
    assert any(m["type"] == "user" and MARKER in m["text"] for m in before["messages"])
    assert any(m["type"] == "assistant" and REPLY in json.dumps(m) for m in before["messages"])
    assert any(
        item["type"] == "tool" and item["state"]["status"] == "completed"
        and TOOL_MARKER in json.dumps(item["state"]["content"])
        for m in before["messages"] if m["type"] == "assistant" for item in m["content"]
    )
    assert "fixture-pending-do-not-run" not in payload.read_text()
    source_inbox = api(source, "get", f"/api/session/{session}/inbox")
    assert "fixture-pending-do-not-run" in json.dumps(source_inbox)

    import_args = ("session", "import", "--standalone", str(payload),
                   "--directory", str(target / "project"))
    cli(target, *import_args)
    after = json.loads(cli(target, *export_args).stdout)
    assert after["info"]["id"] == session
    assert after["info"]["location"]["directory"] == str(target / "project")
    assert before["messages"] == after["messages"]
    assert api(target, "get", f"/api/session/{session}/inbox") == []
    duplicate = cli(target, *import_args, ok=False)
    assert "Session already exists" in duplicate.stderr
    assert json.loads(cli(target, *export_args).stdout)["messages"] == after["messages"]
    assert len(requests) == 2

    cli(target, *run_args, FOLLOW_UP)
    assert len(requests) == 3
    continued_request = requests[-1]
    assert any(m["role"] == "user" and MARKER in json.dumps(m) for m in continued_request)
    assert any(m["role"] == "assistant" and REPLY in json.dumps(m) for m in continued_request)
    assert any(m["role"] == "tool" and TOOL_MARKER in json.dumps(m) for m in continued_request)
    assert FOLLOW_UP in json.dumps(continued_request[-1])
    continued = json.loads(cli(target, *export_args).stdout)
    assert continued["messages"][:len(after["messages"])] == after["messages"]
    assert any(m["type"] == "assistant" and RESTORED in json.dumps(m) for m in continued["messages"])
    print(json.dumps({
        "opencode_version": cli(target, "--version").stdout.strip(),
        "session_id_preserved": True,
        "target_workspace_rebound": True,
        "messages_preserved": len(after["messages"]),
        "concurrent_checkpoint_captures": 8,
        "unique_checkpoints_created": 1,
        "distinct_checkpoints_preserved": True,
        "invalid_duplicate_message_ids_rejected": True,
        "duplicate_import_rejected_without_transcript_changes": True,
        "duplicate_import_cli_exit_status": duplicate.returncode,
        "pending_input_transferred": False,
        "restored_history_received_by_local_provider": True,
        "restored_tool_result_received_by_local_provider": True,
        "new_reply_persisted_in_same_session": True,
        "provider_requests": len(requests),
        "external_provider_requests": 0,
    }, indent=2))


def isolated():
    with HTTPServer(("127.0.0.1", 0), Provider) as server:
        server.requests = []
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            run_probe(server.server_port, server.requests)
        finally:
            server.shutdown()
            worker.join()


if __name__ == "__main__":
    if sys.argv[1:] == ["--inside"]:
        isolated()
    else:
        binary = Path(os.environ.get(
            "ASSCODE_TEST_BINARY", Path(__file__).resolve().parents[1] / "target/debug/asscode",
        )).resolve(strict=True)
        with tempfile.TemporaryDirectory(prefix="agentforge-") as temp:
            script = Path(temp) / "probe.py"
            shutil.copyfile(__file__, script)
            subprocess.run([
                "bwrap", "--unshare-net", "--unshare-pid", "--die-with-parent", "--clearenv",
                "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
                "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
                "--dev", "/dev", "--proc", "/proc", "--bind", temp, "/work", "--tmpfs", "/tmp",
                "--ro-bind", str(binary), "/agentforge",
                "--setenv", "HOME", "/work", "--setenv", "PATH", "/usr/bin", "--chdir", "/work",
                "/usr/bin/python3", "/work/probe.py", "--inside",
            ], check=True, timeout=120)
