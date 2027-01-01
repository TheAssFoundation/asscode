#!/bin/bash
# window-tests.sh OUTDIR TARGETDIR [TEST|tile:SIZE]...: AssCode's window tests, each on an invisible display of its own, at most 7 at once.
# Without names: every window test, every tile size, then the long chat alone (it measures speed). TARGETDIR holds the built tests.
# ASSCODE_HEADLESS is a folder with run.sh (an invisible cage display) and wlr-randr; default dist/headless (a link, not in git).
# Left out, because they need a model or are helpers of another test: local_route_preview, draft_process_reader.
set -uo pipefail
R=$(cd "$(dirname "$0")/.." && pwd); O=$(realpath -m "$1"); T=$(realpath "$2"); shift 2
H=$(realpath -m "${ASSCODE_HEADLESS:-$R/dist/headless}"); randr=$H/pkg/wlr-randr/x/usr/bin/wlr-randr
test -x "$randr" && test -f "$H/run.sh" || { echo "no invisible display at $H: the window tests cannot run" >&2; exit 1; }
cd "$R"; mkdir -p "$O"; rm -f -- "$O"/window-*.log
BIN=$(CARGO_TARGET_DIR=$T cargo test --locked -p asscode-app --no-run 2>&1 | sed -n 's/^ *Executable unittests src\/main.rs (\(.*\))$/\1/p' | tail -1)
test -x "$BIN" || { echo "no window test program" >&2; exit 1; }
alone=
if [ $# = 0 ]; then
  mapfile -t all < <("$BIN" --list --ignored | sed -n 's/^ui::tests::\(.*\): test$/\1/p' | grep -vxE 'long_chat_stays_cheap|draft_process_reader|local_route_preview|every_page_fits_every_tile')
  [ "${#all[@]}" -ge 15 ] || { echo "only ${#all[@]} window tests found" >&2; exit 1; }
  set -- "${all[@]}" tile:{whole,half,quarter,tall-quarter,eighth,sixteenth,strip}; alone=long_chat_stays_cheap
fi
one() {
  local job=$1 t=$1 tiles= x c s code; case $job in tile:*) t=every_page_fits_every_tile; tiles=${job#tile:};; esac
  x=$(mktemp -d /dev/shm/asscode-xdg.XXXXXX); chmod 700 "$x"; mkdir "$x/shots"
  XDG_RUNTIME_DIR=$x bash "$H/run.sh" "$x/sock" > "$x/cage.log" 2>&1 & c=$!
  for _ in $(seq 100); do [ -s "$x/sock" ] && break; sleep .1; done; s=$(cat "$x/sock")
  XDG_RUNTIME_DIR=$x WAYLAND_DISPLAY=$s "$randr" --output HEADLESS-1 --custom-mode 1280x1000
  (cd crates/asscode-app && env -u DISPLAY -u DBUS_SESSION_BUS_ADDRESS ${tiles:+ASSCODE_TILES=$tiles} ASSCODE_RESIZE="$randr" \
    ASSCODE_ICON_THEME=candy-icons ASSCODE_THEME_FROM="${THEME:-$HOME/.config/gtk-4.0}" ASSCODE_LONG_PROOF="$x/shots" WAYLAND_DISPLAY="$s" \
    GDK_BACKEND=wayland XDG_RUNTIME_DIR="$x" CARGO_TARGET_DIR="$T" timeout 200 "$BIN" --ignored --exact "ui::tests::$t" --nocapture) > "$O/window-$job.log" 2>&1
  code=$?; grep -q '^test result: ok. 1 passed' "$O/window-$job.log" || code=1
  kill "$(cat "$x/sock.pid")" 2>/dev/null; kill $c 2>/dev/null; wait $c 2>/dev/null; rm -rf -- "$x"
  [ $code = 0 ] && echo "ok $job" || { echo "FAILED $job: $O/window-$job.log"; touch "$O/window-failed"; }
}
rm -f -- "$O/window-failed"
for job; do while [ "$(jobs -rp | wc -l)" -ge 7 ]; do wait -n; done; one "$job" & done; wait
[ -z "$alone" ] || one "$alone"
[ ! -e "$O/window-failed" ]
