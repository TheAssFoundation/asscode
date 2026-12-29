#!/bin/bash
# Runs a build or test command line with all build output in RAM, inside a capped systemd scope (the owner's RAM build
# method: nothing is written to the drive, the folder is removed when the command ends, the machine stays usable).
#   scripts/ram-cargo.sh 'cargo clippy --locked --workspace --all-targets -- -D warnings && cargo test --locked --workspace'
# Inside: CARGO_TARGET_DIR (in RAM), CARGO_BUILD_JOBS and MAKEFLAGS (three quarters of the threads, or JOBS=N). Copy what you need out of
# $CARGO_TARGET_DIR in the same command line. Limits: HIGH=24G MAX=32G SWAP=16G. Stop it: systemctl --user stop UNIT.
set -euo pipefail
[ $# -ge 1 ] || { sed -n 2,7p "$0"; exit 2; }
ram=$(mktemp -d /dev/shm/asscode-build.XXXXXX)
trap 'rm -rf -- "$ram"' EXIT
test "$(findmnt -T "$ram" -n -o FSTYPE)" = tmpfs || { echo "not in RAM: $ram" >&2; exit 1; }
jobs=${JOBS:-$(( ($(nproc) * 3 + 3) / 4 ))}
unit="asscode-build-$$"
echo "RAM build: unit $unit.scope, output $ram, $jobs jobs" >&2
systemd-run --user --scope --unit="$unit" -q --collect \
    -p MemoryHigh="${HIGH:-24G}" -p MemoryMax="${MAX:-32G}" -p MemorySwapMax="${SWAP:-16G}" -p CPUQuota="$((jobs * 100))%" \
    /usr/bin/env CARGO_TARGET_DIR="$ram/target" CARGO_BUILD_JOBS="$jobs" MAKEFLAGS="-j$jobs" \
    /usr/bin/bash -c "$*"
