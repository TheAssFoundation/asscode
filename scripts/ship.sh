#!/bin/bash
# ship.sh "commit message" [NEW FILE...]: the owner's rule (1 January 2027): after the tests pass, commit, push to GitHub and install
# locally, every time. In that order, and nothing after the first failure: no commit without every check, no install without the push.
# Commits all changes to files git knows, plus the new files named. Without changes to commit it ships what is committed.
#   --check: run every check and stop there.
# Then the leftovers of finished work go to the trash (scripts/tidy.py).
# It never touches the AUR: that is scripts/aur-publish.sh --owner-asked, only when the owner asked.
# Logs: dist/ship/. The receipt .git/asscode-shipped names the last commit that went all the way; AssCode's finish check reads it.
set -euo pipefail
cd "$(dirname "$0")/.."; R=$PWD; O=$R/dist/ship; only_check=
die() { printf 'NOT SHIPPED. %s\n' "$*" >&2; exit 1; }
[ "${1:-}" = --check ] && { only_check=1; shift; }
message=${1:-}; [ $# = 0 ] || shift; new=("$@")
mkdir -p "$O"; exec 9> "$O/lock"; flock -n 9 || die 'Another ship.sh is running.'
common=$(realpath "$(git rev-parse --git-common-dir)")
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1); [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+-[0-9]+$ ]] || die 'Unexpected version in Cargo.toml.'
app=(crates Cargo.toml Cargo.lock usage-meter packaging scripts/install-web-search.sh)
state() { git rev-parse HEAD; git diff HEAD --binary | sha256sum; for f in ${new[@]+"${new[@]}"}; do sha256sum "$f"; done; }

# Before the long part: everything that would make the end impossible.
if [ -z "$only_check" ]; then
  for f in ${new[@]+"${new[@]}"}; do [ -f "$f" ] || die "No such file: $f"; done
  while IFS= read -r f; do
    for n in ${new[@]+"${new[@]}"}; do [ "$f" = "$n" ] && continue 2; done
    case $f in crates/*|scripts/*|tests/*|packaging/*|usage-meter/*|unreal-guard/*|docs/*) die "New file not named: $f. Name it after the message, or remove it.";; *) echo "left alone, not in git: $f";; esac
  done < <(git ls-files --others --exclude-standard)
  git diff --quiet HEAD && [ ${#new[@]} = 0 ] || [ -n "$message" ] || die 'There are changes: give a commit message.'
  git fetch -q origin main; git merge-base --is-ancestor origin/main HEAD || die 'GitHub main has commits this checkout lacks. Merge them first.'
  installed=$(pacman -Q asscode 2>/dev/null | cut -d' ' -f2 || true)
  if [ "$installed" = "$version" ]; then
    set_in=$(git log -1 --format=%H -G'^version = ' -- Cargo.toml)
    { git diff --quiet "$set_in" -- "${app[@]}" && [ -z "$(printf '%s\n' ${new[@]+"${new[@]}"} | grep -E '^(crates|usage-meter|packaging)/')" ]; } ||
      die "AssCode changed but $version is already installed: raise the version in Cargo.toml and packaging/aur/PKGBUILD, and write its release notes."
  else
    [ -s "packaging/release-notes/v$version.md" ] || die "Missing packaging/release-notes/v$version.md."
    grep -qx "pkgver=${version%-*}" packaging/aur/PKGBUILD && grep -qx "pkgrel=${version#*-}" packaging/aur/PKGBUILD || die "packaging/aur/PKGBUILD has another version than $version."
  fi
fi
before=$(state)

# Every check. The build comes first, then what does not depend on each other runs side by side.
export T=${SHIP_BUILD:-/dev/shm/asscode-ship-$UID} O; mkdir -p -m700 "$T"; rm -f -- "$O"/*.log "$O"/*.failed
run() { local n=$1; shift; if "$@" > "$O/$n.log" 2>&1; then echo "ok $n"; else echo "FAILED $n: $O/$n.log"; touch "$O/$n.failed"; fi; }
tools() {
  local x code=0; x=$(mktemp -d /dev/shm/asscode-tools.XXXXXX); chmod 700 "$x"
  env -u DISPLAY -u WAYLAND_DISPLAY XDG_DATA_HOME="$x/data" XDG_CONFIG_HOME="$x/config" XDG_STATE_HOME="$x/state" timeout 400 "$1" qualify --tools-only || code=1
  python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); c=[c for v in [r["protocol"],*r["tools"].values()] for c in v["cases"]]; print(len(c),"tool checks"); sys.exit(len(c)<200 or not all(x["passed"] for x in c))' "$x/data/asscode/qualification.json" || code=1
  rm -rf -- "$x"; return $code
}
echo "Checking AssCode $version"
run build scripts/ram-cargo.sh 'export CARGO_TARGET_DIR=$T; cargo fmt --all --check && cargo clippy --locked --workspace --all-targets -- -D warnings && cargo build --locked --workspace && cargo test --locked --workspace --no-run'
[ ! -e "$O/build.failed" ] || { grep -E '^(error|warning|Diff)' -A10 "$O/build.log" | head -40 >&2 || true; die 'It does not build cleanly.'; }
B=$T/debug/asscode; export ASSCODE_TEST_BINARY=$B
run workspace scripts/ram-cargo.sh 'CARGO_TARGET_DIR=$T cargo test --locked --workspace' &
run tools tools "$B" &
run usage-meter python3 -B -m unittest discover -s usage-meter/tests &
run unreal-guard python3 -B -m unittest discover -s unreal-guard/tests &
for t in kernel_policy gameplay_gates web_helper gate5_budget; do run $t timeout 300 python3 tests/$t.py & done
run supervisor timeout 300 python3 tests/supervisor.py --portable &
run ship timeout 120 python3 tests/ship.py &
run local_broker timeout 300 python3 tests/local_broker.py "$B" &
run local_dispatch timeout 300 python3 tests/local_dispatch.py "$B" &
run auto_continue timeout 300 python3 -I tests/auto_continue.py "$B" &
run resume_kill timeout 300 python3 -I tests/resume_kill.py "$B" &
wait
run windows scripts/window-tests.sh "$O" "$T"
failed=$(cd "$O" && ls -- *.failed 2>/dev/null | sed 's/\.failed$//' | tr '\n' ' ' || true)
[ -z "$failed" ] || die "These checks failed: $failed. Nothing was committed, pushed or installed."
echo "Every check passed."
[ -z "$only_check" ] || exit 0
[ "$(state)" = "$before" ] || die 'Files changed while the checks ran, so what was tested is not what would be committed. Run it again.'

if ! git diff --quiet HEAD || [ ${#new[@]} != 0 ]; then
  [ ${#new[@]} = 0 ] || git add -- "${new[@]}"
  git add -u; git commit -qm "$message"; echo "Committed $(git log -1 --format='%h %s')"
fi
commit=$(git rev-parse HEAD)
git push origin "$commit:refs/heads/main" 2>&1 | tail -1
git fetch -q origin main; [ "$(git rev-parse origin/main)" = "$commit" ] || die 'GitHub main is not the tested commit.'
echo "On GitHub: $commit"

if [ "$installed" != "$version" ]; then
  export w; w=$(mktemp -d /dev/shm/asscode-pkg.XXXXXX); trap 'rm -rf -- "$w"' EXIT; n=asscode-$version-x86_64.pkg.tar.zst
  if [ -e "dist/$n" ] && [ "$(cat "dist/$n.commit" 2>/dev/null)" = "$commit" ]; then echo "Using the package built from this commit"; else
    cp packaging/aur/* "$w/"; git archive --format=tar.gz --prefix="asscode-$commit/" -o "$w/asscode-$commit.tar.gz" "$commit"
    sum=$(sha256sum "$w/asscode-$commit.tar.gz" | cut -d' ' -f1); sed -i "s/^_commit=.*/_commit=$commit/; s/^sha256sums=.*/sha256sums=('$sum')/" "$w/PKGBUILD"
    printf '%s\n' CARCH=x86_64 CHOST=x86_64-pc-linux-gnu PKGEXT=.pkg.tar.zst SRCEXT=.src.tar.gz 'COMPRESSZST=(zstd -c -T0 -19 -)' "BUILDDIR=$w/build" \
      'OPTIONS=(strip docs !libtool !staticlibs emptydirs zipman purge !debug)' 'INTEGRITY_CHECK=(sha256)' > "$w/mk.conf"
    run package scripts/ram-cargo.sh 'cd "$w" && PKGDEST="$w/out" makepkg --config "$w/mk.conf" -f --noconfirm'
    [ ! -e "$O/package.failed" ] || die 'Pushed, but the package does not build.'
    mkdir "$w/x"; tar -C "$w/x" -xf "$w/out/$n"; run package-tools tools "$w/x/usr/bin/asscode"
    [ ! -e "$O/package-tools.failed" ] || die "Pushed, but the package's own tool checks failed."
    cp "$w/out/$n" "dist/$n"; echo "$commit" > "dist/$n.commit"
  fi
  echo 'Installing: a password window opens.'
  pkexec pacman -U --noconfirm "$R/dist/$n" > "$O/install.log" 2>&1 || die "Pushed and built, but not installed (see $O/install.log). Run ship.sh again to install."
  [ "$(pacman -Q asscode)" = "asscode $version" ] && pacman -Qkk asscode 2>&1 | grep -q ' 0 altered files' || die 'The installed package is not the one built.'
  echo "Installed AssCode $version. An open window stays on the old version until it is opened again."
else
  echo "No change to the program: $version stays installed."
fi
echo "$commit" > "$common/asscode-shipped"; rm -rf -- "$T"
python3 scripts/tidy.py || echo "The leftovers in dist/ were not tidied."
echo "SHIPPED $commit"
