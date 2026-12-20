#!/bin/bash
# One real job through the whole workflow, isolated from the owner's store: a scratch store and project with a bug,
# the real desktop supervisor (notifications to a file, not the screen), a Claude haiku job with AssCode's tools,
# then: review state, the fix on disk, tool calls, diff, evidence page, the "ready for review" notification,
# approve (History) and undo. Costs one small model request on the owner's plan. Exit 0 when every stage passed.
# Usage: scripts/e2e-job.sh [claude|openai|ollama] [asscode-bin-dir]   (default: claude, ~/.local/bin = the installed build)
# Ollama requires an explicit E2E_OLLAMA_MODEL and absolute binary directory. A present guard always applies.
set -u
if [ "${1:-}" = ollama ]; then
    [[ ${E2E_OLLAMA_MODEL:-} =~ ^[a-zA-Z0-9._/-]+:[a-zA-Z0-9._-]+$ && ${2:-} = /* && -x $2/asscode && -x $2/asscode-desktop ]] || exit 2
fi
PROVIDER="${1:-claude}"
BIN="${2:-$HOME/.local/bin}"
case "$PROVIDER" in
    claude) MODEL='"haiku"' ;;
    openai) MODEL=null ;;
    ollama) MODEL="\"${E2E_OLLAMA_MODEL:-qwen2.5-coder:7b}\"" ;;
    *) echo "provider must be claude, openai or ollama" >&2; exit 2 ;;
esac
# Not under /tmp: Codex refuses a CODEX_HOME there.
mkdir -p "$HOME/.cache/asscode-e2e"
T=$(mktemp -d "$HOME/.cache/asscode-e2e/run.XXXXXX")
S="$T/data/asscode"; P="$T/project"
mkdir -p "$S/desktop-inputs" "$P"; chmod 700 "$T/data" "$S" "$S/desktop-inputs"
[ "$PROVIDER" = ollama ] || cp "$HOME/.local/share/asscode/qualification.json" "$S/" 2>/dev/null
# Codex signs in with the owner's AssCode Codex login (read as it is).
[ "$PROVIDER" = openai ] && ln -s "$HOME/.local/share/asscode/codex" "$S/codex"
printf 'def add(a, b):\n    return a - b\n' > "$P/calc.py"
printf 'from calc import add\nassert add(2, 3) == 5, f"add(2, 3) gave {add(2, 3)}"\nprint("tests pass")\n' > "$P/test_calc.py"
printf 'version = 1\nfolders = ["%s"]\n' "$P" > "$T/policy.toml"
printf '%s' "The tests in test_calc.py fail. Fix the bug in calc.py so they pass, then run python3 test_calc.py with bash to prove it. Keep the change minimal." > "$S/desktop-inputs/e2e.txt"
chmod 600 "$S/desktop-inputs/e2e.txt"
export XDG_DATA_HOME="$T/data"
if [ "$PROVIDER" = ollama ]; then
    guard="$HOME/.config/agent-rules/bin/intern"
    export HOME="$T/home"
    mkdir -p "$HOME/.config/agent-rules/bin"
    if [ -e "$guard" ]; then ln -s "$guard" "$HOME/.config/agent-rules/bin/intern" || exit 1; fi
    export XDG_CONFIG_HOME="$T/config" XDG_CACHE_HOME="$T/cache" XDG_STATE_HOME="$T/state"
    mkdir -p "$T/config/asscode"
    echo local_only=true > "$T/config/asscode/providers.toml"
    "$BIN/asscode" qualify --for ollama --json >"$T/tools.json" || { echo "Tool qualification failed in $T";exit 1; }
    cp "$P/test_calc.py" "$T/original-test.py"
    if (cd "$P" && python3 -B test_calc.py) >"$T/before.log" 2>&1;then exit 1;fi
fi
ASSCODE_NOTIFY=1 ASSCODE_NOTIFY_LOG="$T/notifications.log" setsid "$BIN/asscode-desktop" --supervise "$S" > "$T/supervisor.log" 2>&1 < /dev/null &
SUP=$!
cleanup() {
    "$BIN/asscode" stop "$S" > /dev/null 2>&1
    for _ in $(seq 1 20); do [ -d "/proc/$SUP" ] || break; sleep 0.5; done
    [ -d "/proc/$SUP" ] && kill -TERM "$SUP" 2>/dev/null
}
trap cleanup EXIT
sleep 3
fail=0
check() { if eval "$2"; then echo "PASS  $1"; else echo "FAIL  $1"; fail=1; fi; }
"$BIN/asscode" queue add "$S" > /dev/null <<E
{"key":"e2e-fix-calc","title":"E2E: fix the calc bug","priority":"normal","handoff_key":null,"steps":[{"kind":"provider","provider":"$PROVIDER","model":$MODEL,"prompt":"$S/desktop-inputs/e2e.txt","timeout_secs":1500,"policy":"$T/policy.toml"}]}
E
state() { "$BIN/asscode" queue list "$S" | python3 -c "import json,sys
d=json.load(sys.stdin); ts=d if isinstance(d,list) else d.get('tasks',[]); print(' '.join(t['state'] for t in ts if t['key']=='e2e-fix-calc'))"; }
for _ in $(seq 1 360); do case "$(state)" in queued|starting|running) sleep 5;; *) break;; esac; done
echo "provider: $PROVIDER"
check "the job waits for review" '[ "$(state)" = waiting_review ]'
check "the bug is fixed on disk" 'grep -q "return a + b" "$P/calc.py"'
A=$(dirname "$(find "$S/attempts" -name tools.jsonl | head -1)")
check "the model edited the file and ran the test through AssCode" 'grep -q -E "\"tool\":\"(edit_file|write_file)\"" "$A/tools.jsonl" && grep -q "exit status 0" "$A/tools.jsonl"'
check "build caches stayed out of the project" '[ ! -e "$P/__pycache__" ]'
if [ "$PROVIDER" = ollama ]; then
    check "original test is unchanged" 'cmp "$T/original-test.py" "$P/test_calc.py"'
    check "independent original test" '(cd "$P" && python3 -I -B -c "import sys;sys.path.insert(0, str(__import__(\"pathlib\").Path.cwd()));exec(open(\"$T/original-test.py\").read())")'
fi
check "the diff is the one-line fix" '"$BIN/asscode" changes "$S" e2e-fix-calc | grep -q "+    return a + b"'
check "the evidence page is built" '"$BIN/asscode" evidence "$S" e2e-fix-calc | grep -q job-e2e-fix-calc.html'
sleep 3
check "the owner was notified (ready for review)" 'grep -q "Job ready for review" "$T/notifications.log"'
[ "$fail" = 0 ] || { echo "kept for inspection: $T"; exit 1; }
"$BIN/asscode" queue approve "$S" e2e-fix-calc "e2e check" > /dev/null
check "approved, in History" '[ "$(state)" = approved ]'
"$BIN/asscode" undo "$S" e2e-fix-calc > /dev/null
check "undo restores the file" 'grep -q "return a - b" "$P/calc.py"'
[ $fail = 0 ] && [ "${E2E_KEEP:-0}" = 0 ] && rm -rf "$T" || echo "kept for inspection: $T"
exit $fail
