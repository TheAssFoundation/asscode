#!/usr/bin/env python3
"""scripts/ship.sh in a made-up project: pretend GitHub (a bare repository), pacman, password window and build.

Proves the order (checks, commit, push, install), that nothing happens after a failure, and that the AUR is never contacted.
Also that the AUR scripts refuse without --owner-asked. No network, nothing installed.
"""
import json, os, pathlib, shutil, subprocess, sys, tempfile, time

REPO = pathlib.Path(__file__).resolve().parents[1]
QUALIFY = '''#!/bin/bash
mkdir -p "$XDG_DATA_HOME/asscode"
python3 -c 'import json; c=[{"passed":True}]*250; print(json.dumps({"protocol":{"cases":c},"tools":{}}))' > "$XDG_DATA_HOME/asscode/qualification.json"
'''


class World:
    def __init__(self, dir):
        self.dir, self.repo, self.bin = dir, dir / "repo", dir / "bin"
        self.calls = dir / "calls"
        self.calls.write_text("")
        for folder in ("scripts", "tests", "crates", "packaging/aur", "packaging/release-notes", "usage-meter/tests", "unreal-guard/tests"):
            (self.repo / folder).mkdir(parents=True)
        self.bin.mkdir()
        shutil.copy(REPO / "scripts/ship.sh", self.repo / "scripts/ship.sh")
        for name in ("kernel_policy", "gameplay_gates", "web_helper", "gate5_budget", "local_dispatch", "supervisor", "ship", "local_broker", "auto_continue", "resume_kill"):
            self.put(f"tests/{name}.py", f"import os,sys\nsys.exit(os.environ.get('FAIL') == '{name}')\n")
        for folder in ("usage-meter", "unreal-guard"):
            self.put(f"{folder}/tests/test_x.py", "import unittest\nclass T(unittest.TestCase):\n    def test_x(self): pass\n")
        # Stands in for cargo and makepkg: the build leaves a program, makepkg a package.
        self.put("scripts/ram-cargo.sh", f'''#!/bin/bash
case $1 in
*makepkg*) [ "$FAIL" != package ] || exit 1; mkdir -p "$w/p/usr/bin" "$w/out"; cp "{dir}/qualify" "$w/p/usr/bin/asscode"; :
  v=$(sed -n 's/^version = "\\(.*\\)"$/\\1/p' Cargo.toml); tar -C "$w/p" --zstd -cf "$w/out/asscode-$v-x86_64.pkg.tar.zst" usr;;
*"cargo fmt"*) [ "$FAIL" != build ] || exit 1; mkdir -p "$T/debug"; cp "{dir}/qualify" "$T/debug/asscode";;
*) [ "$FAIL" != workspace ];;
esac
''', True)
        self.put("scripts/window-tests.sh", '#!/bin/bash\n[ "$FAIL" != windows ] || exit 1\n[ -z "$TOUCH" ] || echo late >> crates/code\n', True)
        (dir / "qualify").write_text(QUALIFY); (dir / "qualify").chmod(0o755)
        self.put(".gitignore", "dist/\n__pycache__/\n"); self.put("crates/code", "one\n"); self.version("1.0.1-1")
        self.tool("pacman", f'case $1 in -Q) echo "asscode $(cat {dir}/installed)";; -Qkk) echo "asscode: 1 total files, 0 altered files";; esac')
        self.tool("pkexec", f'echo "install $*" >> {self.calls}; basename "${{@: -1}}" | sed "s/^asscode-//; s/-x86_64.*//" > {dir}/installed')
        (dir / "trash").mkdir()
        self.tool("gio", f'[ "$1 $2" = "trash --" ] && mv -- "$3" {dir}/trash/')
        shutil.copy(REPO / "scripts/tidy.py", self.repo / "scripts/tidy.py")
        self.put("BACKLOG.md", "| Id | Requirement | Status | What remains |\n|---|---|---|---|\n"
                 "| AC-1 | pictures in dist/open-work/a.png | Implemented but Unverified | the owner |\n| AC-2 | dist/finished/a.png | Done | |\n")
        for name in ("ssh", "curl", "gh"):
            self.tool(name, f'echo "{name} $*" >> {self.calls}; exit 1')
        (dir / "installed").write_text("1.0.1-1\n")
        self.git("init", "-q", "--bare", "-b", "main", str(dir / "hub.git"), cwd=dir)
        self.git("init", "-q", "-b", "main"); self.git("remote", "add", "origin", str(dir / "hub.git"))
        self.git("add", "."); self.git("commit", "-qm", "start"); self.git("push", "-q", "origin", "main")

    def put(self, path, text, run=False):
        (self.repo / path).write_text(text)
        if run: (self.repo / path).chmod(0o755)

    def tool(self, name, body):
        (self.bin / name).write_text(f"#!/bin/bash\n{body}\n"); (self.bin / name).chmod(0o755)

    def version(self, text):
        number, release = text.split("-")
        self.put("Cargo.toml", f'version = "{text}"\n'); self.put(f"packaging/release-notes/v{text}.md", "notes\n")
        self.put("packaging/aur/PKGBUILD", f"pkgver={number}\npkgrel={release}\n_commit=x\nsha256sums=('x')\n")

    def env(self, **extra):
        return {"PATH": f"{self.bin}:/usr/bin", "HOME": str(self.dir), "GIT_CONFIG_NOSYSTEM": "1", "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@x",
                "HANDOFF_ROOT": str(self.dir / "briefs"), "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@x", "SHIP_BUILD": str(self.dir / "build"), "FAIL": "", "TOUCH": "", **extra}

    def git(self, *args, cwd=None):
        return subprocess.run(["/usr/bin/git", *args], cwd=cwd or self.repo, env=self.env(), check=True, capture_output=True, text=True).stdout.strip()

    def ship(self, *args, **extra):
        done = subprocess.run(["bash", "scripts/ship.sh", *args], cwd=self.repo, env=self.env(**extra), capture_output=True, text=True)
        return done.returncode, done.stdout + done.stderr

    def leftovers(self):
        """What earlier work left in dist/, two days old but for one folder."""
        ledger = self.dir / "briefs/.handoffs/ledger.json"; ledger.parent.mkdir(parents=True)
        ledger.write_text(json.dumps({"entries": [{"status": "awaiting_verification", "evidence": [str(self.repo / "dist/in-review/review.html")]},
                                                  {"status": "done", "evidence": [str(self.repo / "dist/finished/a.png")]}]}))
        for name in ("open-work", "in-review", "finished", "never-named", "today", "headless"):
            (self.repo / "dist" / name).mkdir(parents=True); self.put(f"dist/{name}/a.png", "x")
        for old in ("1.0.9-1", "1.0.10-1", "1.0.0-1"):
            self.put(f"dist/asscode-{old}-x86_64.pkg.tar.zst", "x"); self.put(f"dist/asscode-{old}-x86_64.pkg.tar.zst.commit", "x")
        for path in (self.repo / "dist").rglob("*"):
            if "today" not in str(path): os.utime(path, (time.time() - 2 * 86400,) * 2)

    def dist(self):
        return {path.name for path in (self.repo / "dist").iterdir()}

    def seen(self):
        """Head here, head on the pretend GitHub, the installed version, and every outside call."""
        return self.git("rev-parse", "HEAD"), self.git("rev-parse", "main", cwd=self.dir / "hub.git"), (self.dir / "installed").read_text().strip(), self.calls.read_text()


def main():
    with tempfile.TemporaryDirectory(prefix="asscode-ship.") as temp:
        w = World(pathlib.Path(temp).resolve())
        w.leftovers(); before = w.dist()
        start = w.seen()
        receipt = w.repo / ".git/asscode-shipped"

        def refused(words, *args, **extra):
            code, out = w.ship(*args, **extra)
            assert code != 0 and words in out, (words, code, out)
            assert w.seen() == start and not receipt.exists(), ("something happened after a refusal", out)
            assert before <= w.dist() and not list((w.dir / "trash").iterdir()), ("tidied before it was on GitHub", out)

        w.put("crates/code", "two\n")
        refused("raise the version", "change")
        w.version("1.0.2-1")
        refused("New file not named: packaging/release-notes/v1.0.2-1.md", "change")
        new = "packaging/release-notes/v1.0.2-1.md"
        for broken in ("build", "workspace", "kernel_policy", "supervisor", "resume_kill", "windows"):
            refused("NOT SHIPPED", "change", new, FAIL=broken)
        refused("Files changed while the checks ran", "change", new, TOUCH="1")
        w.put("crates/code", "two\n")
        code, out = w.ship("--check")
        assert code == 0 and w.seen() == start, out

        code, out = w.ship("change", new)
        head, hub, installed, calls = w.seen()
        assert code == 0 and "SHIPPED" in out, out
        assert head == hub != start[0] and installed == "1.0.2-1", (head, hub, installed)
        assert receipt.read_text().strip() == head and w.git("status", "--porcelain") == ""
        assert calls.count("install ") == 1 and calls.startswith("install pacman -U"), calls

        # On GitHub: the leftovers of finished work are in the trash, what open work needs is not, nor the newest two packages.
        gone = {path.name for path in (w.dir / "trash").iterdir()}
        package = "asscode-{}-x86_64.pkg.tar.zst".format
        assert gone == {"finished", "never-named", package("1.0.0-1"), package("1.0.0-1") + ".commit", package("1.0.2-1"), package("1.0.2-1") + ".commit"}, gone
        assert w.dist() == before - gone | {"ship"}, w.dist()
        # A folder with a file kept in git stays, whatever its age.
        (w.repo / "dist/evidence").mkdir(); w.put("dist/evidence/page", "x"); w.git("add", "-f", "dist/evidence"); w.git("commit", "-qm", "evidence"); w.git("push", "-q", "origin", "HEAD:main")
        for path in (w.repo / "dist/evidence/page", w.repo / "dist/evidence"): os.utime(path, (1, 1))
        w.git("fetch", "-q"); done = subprocess.run([sys.executable, "scripts/tidy.py"], cwd=w.repo, env=w.env(), capture_output=True, text=True)
        assert done.returncode == 0 and "evidence" in w.dist(), ("tidied a file kept in git", done)
        # A commit that is not on GitHub: nothing is tidied.
        (w.repo / "dist/late").mkdir(); os.utime(w.repo / "dist/late", (1, 1)); w.git("commit", "-q", "--allow-empty", "-m", "here only")
        done = subprocess.run([sys.executable, "scripts/tidy.py"], cwd=w.repo, env=w.env(), capture_output=True, text=True)
        assert done.returncode != 0 and "not on GitHub" in done.stderr and "late" in w.dist(); w.git("reset", "-q", "--soft", "HEAD^")

        # A change outside the program: committed and pushed, nothing installed again.
        w.put("tests/web_helper.py", "pass\n")
        code, out = w.ship("only a test")
        assert code == 0 and "No change to the program" in out and w.seen()[3] == calls, out
        # Work on GitHub this checkout lacks is never overwritten.
        w.git("clone", "-q", str(w.dir / "hub.git"), str(w.dir / "other"), cwd=w.dir)
        (w.dir / "other/else").write_text("x"); w.git("add", ".", cwd=w.dir / "other"); w.git("commit", "-qm", "else", cwd=w.dir / "other"); w.git("push", "-q", cwd=w.dir / "other")
        w.put("tests/web_helper.py", "pass # again\n")
        code, out = w.ship("again")
        assert code != 0 and "GitHub main has commits" in out, out
        assert "ssh" not in w.seen()[3] and "gh " not in w.seen()[3] and "curl" not in w.seen()[3]

        # The AUR scripts do nothing unless told that the owner asked.
        for script in (["scripts/aur-publish.sh"], ["scripts/finish-release.sh", subprocess.run(["git", "rev-parse", "HEAD"], cwd=REPO, capture_output=True, text=True).stdout.strip()]):
            done = subprocess.run(["bash", str(REPO / script[0]), *script[1:]], env=w.env(), capture_output=True, text=True)
            assert done.returncode != 0 and "owner asked" in done.stderr, (script, done.stderr)
        assert w.seen()[3] == calls
        print("ship: 9 refusals changed nothing; a pass committed, pushed and installed once; the AUR was never contacted; leftovers went to the trash only after the push")


if __name__ == "__main__":
    sys.exit(main())
