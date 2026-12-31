"""Contract fixtures. These receipts do not claim to come from an Unreal run."""

from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

BINARY = Path(os.environ.get(
    "ASSCODE_TEST_BINARY", Path(__file__).resolve().parents[1] / "target/debug/asscode",
)).resolve(strict=True)
GATES = ("implementation", "compilation", "integration", "activation", "runtime", "regression")


def verify(root):
    def artifact(name):
        data = f"synthetic gate fixture: {name}\n".encode()
        (root / name).write_bytes(data)
        return {"reference": name, "sha256": hashlib.sha256(data).hexdigest()}

    rule = {
        "kind": "gameplay_gates", "feature": "checkpoint-door", "workspace_revision": "2" * 64,
        "production_map": "/Game/Maps/City", "actors": ["City.Door"],
        "runtime_checks": ["opens after quest unlock"], "regression_checks": ["player can spawn", "existing lock still works"],
    }
    build = {"build_id": "fixture-build", "production_map": rule["production_map"]}
    run = dict(build, run_id="fixture-run", mode="production_gameplay")
    code, asset = artifact("door.cpp.snapshot"), artifact("door.asset.snapshot")
    report = {
        "feature": rule["feature"], "workspace_revision": rule["workspace_revision"],
        "implementation": {"id": "impl", "code": [code], "assets": [asset]},
        "compilation": {"id": "build", "build_id": build["build_id"], "exit_status": 0,
                        "log": artifact("build.log")},
        "integration": {"id": "integration", **build,
                        "references": [{"actor": "City.Door", "implementation": asset["reference"]}]},
        "activation": {"id": "activation", "run": dict(run), "observed_enabled": True,
                       "observation": artifact("activation.json")},
        "runtime": {"id": "runtime", "run": dict(run), "checks": [
            {"name": rule["runtime_checks"][0], "passed": True, "evidence": artifact("runtime.json")}]},
        "regression": {"id": "regression", "run": dict(run, run_id="regression-run"), "checks": [
            {"name": name, "passed": True, "evidence": artifact(f"regression-{index}.json")}
            for index, name in enumerate(rule["regression_checks"])]},
    }

    def invoke(value, code):
        result = subprocess.run(
            [BINARY, "policy", "verify-evidence", json.dumps(rule), root], input=json.dumps(value),
            text=True, capture_output=True, timeout=6,
        )
        assert result.returncode == code, (result.returncode, result.stdout, result.stderr)
        return json.loads(result.stdout if code == 0 else result.stderr)

    success = invoke(report, 0)
    assert (success["runtime_passed"], success["regression_passed"]) == (1, 2)
    for gate in GATES:
        missing = deepcopy(report)
        del missing[gate]
        assert "all six" in invoke(missing, 1)["error"]
    cases = [
        (("implementation", "assets"), [], "code and asset"),
        (("compilation", "exit_status"), 1, "successful build"),
        (("integration", "references", 0, "actor"), "DemoOnly.Door", "production actor"),
        (("activation", "run", "mode"), "editor_preview", "activation"),
        (("activation", "observed_enabled"), False, "activation"),
        (("runtime", "run", "run_id"), "other-run", "where activation was observed"),
        (("runtime", "checks", 0, "passed"), False, "runtime verification"),
        (("regression", "checks"), [], "regression"),
        (("regression", "run", "build_id"), "old-build", "verified build"),
        (("regression", "id"), "runtime", "six separate"),
        (("workspace_revision",), "9" * 64, "workspace revision"),
    ]
    for path, value, message in cases:
        invalid = deepcopy(report)
        node = invalid
        for key in path[:-1]:
            node = node[key]
        node[path[-1]] = value
        assert message in invoke(invalid, 1)["error"]
    (root / "runtime.json").write_text("artifact changed after receipt\n")
    assert "digest does not match" in invoke(report, 1)["error"]
    artifact("runtime.json")
    verify_queue(root, rule, report)
    print(json.dumps({"all_six_gates_required": True, "invalid_cases_rejected": len(cases) + 7,
                      "production_map_build_and_run_tied_together": True,
                      "artifact_digest_checked": True, "native_queue_gates_review_and_approval": True,
                      "real_gameplay_executions": 0}, indent=2))


def verify_queue(root, rule, report):
    workspace, store, receipt = (root / name for name in ("workspace", "store", "report.json"))
    workspace.mkdir()
    (workspace / "README").write_text("Synthetic workspace used to verify the native queue gate.\n")

    def git(*args):
        return subprocess.check_output([
            "/usr/bin/git", "-c", "user.name=AssCode fixture", "-c", "user.email=fixture@example.invalid", *args,
        ], cwd=workspace, env={"PATH": "/usr/bin", "HOME": str(root), "GIT_CONFIG_NOSYSTEM": "1",
                               "GIT_CONFIG_GLOBAL": "/dev/null"}, text=True).strip()

    git("init", "-q", "-b", "test")
    git("add", "README")
    git("commit", "-qm", "fixture checkpoint")
    report = deepcopy(report)
    report["workspace_revision"] = hashlib.sha256(git("rev-parse", "HEAD").encode()).hexdigest()
    receipt.write_text(json.dumps(report))
    spec = {
        "key": "gameplay", "title": "Queue fixture", "priority": "high", "kind": "gameplay",
        "steps": [{"kind": "fixture", "millis": 10, "outcome": "pass"}],
        "gameplay": {"workspace": str(workspace), **{
            key: value for key, value in rule.items() if key not in ("kind", "workspace_revision")
        }},
    }

    def queue(action, *args, data=None, code=0):
        result = subprocess.run([BINARY, "queue", action, store, *args], input=data,
                                text=True, capture_output=True, timeout=7)
        assert result.returncode == code, (action, result.stdout, result.stderr)
        return json.loads(result.stdout or result.stderr)

    without_contract = deepcopy(spec)
    del without_contract["gameplay"]
    queue("add", data=json.dumps(without_contract), code=1)
    assert queue("add", data=json.dumps(spec))["created"]
    with subprocess.Popen([BINARY, "serve", store, "1", "--fixtures"]) as service:
        try:
            deadline = time.monotonic() + 6
            while time.monotonic() < deadline:
                task, = queue("list")["tasks"]
                if task["state"] == "blocked":
                    break
                time.sleep(0.03)
            assert task["state"] == "blocked" and task["next_step"] == 1, task
            queue("approve", "gameplay", "No attached receipts", code=1)
            queue("resume", "gameplay", "Cannot bypass evidence by retrying", code=1)
            invalid = deepcopy(report)
            del invalid["runtime"]
            receipt.write_text(json.dumps(invalid))
            queue("gameplay-evidence", "gameplay", receipt, code=1)
            receipt.write_text(json.dumps(report))
            assert queue("gameplay-evidence", "gameplay", receipt)["runtime_passed"] == 1
            queue("revise", "gameplay", "Repeat the final step")
            deadline = time.monotonic() + 6
            while time.monotonic() < deadline:
                task, = queue("list")["tasks"]
                if task["state"] == "blocked":
                    break
                time.sleep(0.03)
            assert task["state"] == "blocked" and task["next_step"] == 1, task
            queue("approve", "gameplay", "Earlier attachment is no longer sufficient", code=1)
            assert queue("gameplay-evidence", "gameplay", receipt)["runtime_passed"] == 1
            (workspace / "README").write_text("Changed workspace after collecting evidence.\n")
            queue("approve", "gameplay", "Reject stale workspace", code=1)
            (workspace / "README").write_text("Synthetic workspace used to verify the native queue gate.\n")
            queue("approve", "gameplay", "Operator independently reviewed six fixture receipts")
            assert queue("list")["tasks"][0]["state"] == "approved"
        finally:
            service.terminate()
            service.wait(timeout=6)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="asscode-gameplay-gates-") as directory:
        verify(Path(directory))
