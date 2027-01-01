#!/usr/bin/env python3
"""tidy.py [--dry]: the owner's rule of 1 January 2027: once something is on GitHub, its leftovers go to the trash.

ship.sh runs it after a push and install. It clears only dist/, which git ignores:
  - packages and their notes, except the newest two (the one before is the way back);
  - folders of finished work: pictures, logs and trial output.
A folder stays while a BACKLOG.md row that is still open names it, while an unfinished handoff names it as evidence, while
something in it changed in the last day, when git keeps a file of it, or when it is a tool (KEEP). Everything goes to the desktop's trash, the owner's
backup; this never empties the trash and never deletes for good. Nothing goes while HEAD is not on GitHub's main.
"""
import json, os, pathlib, re, subprocess, sys, time

REPO = pathlib.Path(__file__).resolve().parents[1]
DIST = REPO / "dist"
KEEP = {"headless", "ship"}
OPEN = ("Pending", "In Progress", "Blocked", "Implemented but Unverified")
LEDGER = pathlib.Path(os.environ.get("HANDOFF_ROOT", "~/Documents/to-do tasks")).expanduser() / ".handoffs/ledger.json"


def newest(path):
    """The last change of anything in `path`; links are not followed."""
    times = [path.lstat().st_mtime]
    for folder, _, files in os.walk(path):
        times += [os.lstat(os.path.join(folder, name)).st_mtime for name in files]
    return max(times)


def in_use():
    """Names under dist/ that open work refers to."""
    rows = [line for line in (REPO / "BACKLOG.md").read_text().splitlines() if line.startswith("|")]
    text = "\n".join(line for line in rows if any(cell.strip().startswith(OPEN) for cell in line.split("|")))
    if LEDGER.exists():     # one that cannot be read stops the script: better too much left than too little
        entries = json.loads(LEDGER.read_text())["entries"]
        text += "\n" + "\n".join(json.dumps(e, ensure_ascii=False) for e in entries if e["status"] != "done")
    return set(re.findall(r"\bdist/([\w.-]*\w)", text))


def leftovers():
    version = lambda path: [int(n) for n in re.findall(r"\d+", path.name.split("-x86_64")[0])]
    packages = sorted(DIST.glob("asscode-*-x86_64.pkg.tar.zst"), key=version)
    tracked = subprocess.run(["git", "-C", REPO, "ls-files", "dist"], capture_output=True, text=True, check=True).stdout
    used = in_use() | KEEP | {line.split("/")[1] for line in tracked.splitlines()}
    old = [package for package in packages[:-2] if package.name not in used]
    found = [file for package in old for file in (package, package.with_name(package.name + ".commit")) if file.exists()]
    for folder in sorted(DIST.iterdir()):
        if folder.is_dir() and not folder.is_symlink() and folder.name not in used and time.time() - newest(folder) > 86400:
            found.append(folder)
    return found


def main():
    git = lambda *args: subprocess.run(["git", "-C", REPO, *args], capture_output=True, text=True, check=True).stdout.strip()
    if git("rev-parse", "HEAD") != git("rev-parse", "origin/main"):
        sys.exit("tidy: HEAD is not on GitHub, nothing was moved")
    found = leftovers() if DIST.is_dir() else []
    if "--dry" in sys.argv[1:]:
        print("\n".join(str(path.relative_to(REPO)) for path in found) or "nothing to tidy")
        return
    for path in found:
        subprocess.run(["gio", "trash", "--", path], capture_output=True)
    left = [path.name for path in found if os.path.lexists(path)]
    print(f"Tidied: {len(found) - len(left)} leftover(s) of dist/ in the trash" + (f"; could not move {', '.join(left)}" if left else ""))


if __name__ == "__main__":
    main()
