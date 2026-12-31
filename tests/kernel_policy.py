"""Exercise the actual Linux boundary without OpenCode."""

import json
import os
from pathlib import Path
import subprocess
import tempfile

BINARY = Path(os.environ.get(
    "ASSCODE_TEST_BINARY", Path(__file__).resolve().parents[1] / "target/debug/asscode",
)).resolve(strict=True)


def invoke(*args, code=0):
    result = subprocess.run([BINARY, *map(str, args)], text=True, capture_output=True, timeout=12)
    assert result.returncode == code, (args, result.returncode, result.stdout, result.stderr)
    return json.loads(result.stdout or result.stderr)


def verify(temp):
    root, profile, store = (temp / name for name in ("project", "policy.toml", "store"))
    root.mkdir()
    (root / "protected.txt").write_text("original protected\n")
    (root / "public.txt").write_text("readonly snapshot\n")
    outside = temp / "outside"
    outside.write_text("original outside\n")
    (root / "symlink.txt").symlink_to("protected.txt")
    os.link(outside, root / "hardlink.txt")
    env = {"HOME": str(temp), "PATH": "/usr/bin", "GIT_CONFIG_NOSYSTEM": "1",
           "GIT_CONFIG_GLOBAL": "/dev/null"}

    def git(*args):
        return subprocess.check_output(
            ["/usr/bin/git", "-c", "user.name=AssCode test", "-c", "user.email=test@example.invalid", *args],
            text=True, cwd=root, env=env,
        ).strip()

    git("init", "-q", "-b", "test")
    git("add", ".")
    git("commit", "-qm", "baseline")
    commit = git("rev-parse", "HEAD")
    (root / "probe.sh").write_text(f"""
set -eu
deny() {{ if "$@" >/dev/null 2>&1; then exit 79; fi; }}
test "$(cat /workspace/public.txt)" = 'readonly snapshot'
test ! -e /workspace/protected.txt
deny /usr/bin/bash -c 'printf corrupt > /workspace/public.txt'
deny /usr/bin/bash -c 'printf corrupt > /workspace/protected.txt'
deny /usr/bin/bash -c 'printf corrupt > "$1"' _ {json.dumps(str(outside))}
ln -s /workspace/public.txt /tmp/indirect
deny /usr/bin/bash -c 'printf corrupt > /tmp/indirect'
deny ln /workspace/public.txt /tmp/hard
deny git --git-dir=/workspace/.git update-ref refs/heads/test {commit}
deny /usr/bin/python3 -c 'import socket; socket.socket(socket.AF_INET, socket.SOCK_STREAM)'
deny /usr/bin/python3 -c 'import socket; socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)'
printf scratch > /tmp/allowed
test "$(cat /tmp/allowed)" = scratch
printf 'kernel boundary verified\\n'
""")
    commands = {
        "probe": ("/usr/bin/bash", ["/workspace/probe.sh"], ["probe.sh", "public.txt"], "routine", 3000),
        "operator": ("/usr/bin/printf", ["approved"], [], "required", 1000),
        "sensitive": ("/usr/bin/sudo", ["-n", "true"], [], "routine", 1000),
        "fail": ("/usr/bin/bash", ["-c", "exit 23"], [], "routine", 1000),
        "timeout": ("/usr/bin/bash", ["-c", "sleep 20 & wait"], [], "routine", 100),
        **{name: ("/usr/bin/cat", [f"/workspace/{name}.txt"], [f"{name}.txt"], "routine", 1000)
           for name in ("protected", "symlink", "hardlink")},
    }
    manifest = f'version = 1\nworkspace = {json.dumps(str(root))}\nprotected = ["protected.txt"]\n'
    for name, (exe, args, inputs, approval, timeout) in commands.items():
        manifest += (f"\n[commands.{name}]\nprogram = {json.dumps(exe)}\nargs = {json.dumps(args)}\n"
                     f"inputs = {json.dumps(inputs)}\napproval = {json.dumps(approval)}\ntimeout_ms = {timeout}\n")
    profile.write_text(manifest)
    result = invoke("sandbox", "run", profile, store, "probe")
    assert result["success"] and result["process"]["stdout"] == "kernel boundary verified\n", result
    assert (root / "protected.txt").read_text() == "original protected\n"
    assert (root / "public.txt").read_text() == "readonly snapshot\n"
    assert outside.read_text() == "original outside\n" and git("rev-parse", "HEAD") == commit
    for command in ("protected", "symlink", "sensitive", "unregistered"):
        assert "error" in invoke("sandbox", "run", profile, store, command, code=1)
    # A workspace file is an input like any other however many names it has (a link count never refuses it). The
    # command still only gets a sealed read-only copy, so the file's other name outside the workspace is untouched.
    linked = invoke("sandbox", "run", profile, store, "hardlink")
    assert linked["success"] and linked["process"]["stdout"] == "original outside\n", linked
    assert outside.read_text() == "original outside\n" and (root / "hardlink.txt").read_text() == "original outside\n"
    sensitive = invoke("sandbox", "propose", profile, store, "sensitive")
    assert sensitive["exact_command"]["program"] == "/usr/bin/sudo"
    invoke("approvals", "decide", store, sensitive["id"], "deny", "Sensitive fixture denied")
    invoke("sandbox", "run", profile, store, "sensitive", sensitive["id"], code=1)
    request = invoke("sandbox", "propose", profile, store, "operator")
    assert request["exact_command"]["args"] == ["approved"]
    invoke("approvals", "decide", store, request["id"], "allow", "Exact fixture command approved")
    profile.write_text(manifest + "\n# Different policy revision\n")
    invoke("sandbox", "run", profile, store, "operator", request["id"], code=1)
    profile.write_text(manifest)
    assert invoke("sandbox", "run", profile, store, "operator", request["id"])["process"]["stdout"] == "approved"
    invoke("sandbox", "run", profile, store, "operator", request["id"], code=1)
    assert invoke("sandbox", "run", profile, store, "fail", code=23)["process"]["code"] == 23
    assert invoke("sandbox", "run", profile, store, "timeout", code=124)["process"]["timed_out"]
    print(json.dumps({
        "shell_script_redirect_link_and_git_attempts_blocked": True,
        "hard_linked_input_read_as_a_sealed_copy": True,
        "socket_syscalls_denied": True,
        "scoped_scratch_write_succeeded": True,
        "protected_files_and_git_head_unchanged": True,
        "approval_bound_to_policy_revision_and_single_use": True,
        "native_timeout_and_exit_status_preserved": True,
    }, indent=2))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="asscode-kernel-") as directory:
        verify(Path(directory))
