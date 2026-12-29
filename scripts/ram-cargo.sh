#!/bin/bash
# Runs a build or test command line with all build output in RAM, inside a capped systemd scope (the owner's RAM build
# method: nothing is written to the drive, the folder is removed when the command ends, the machine stays usable).
#   scripts/ram-cargo.sh 'cargo clippy --locked --workspace --all-targets -- -D warnings && cargo test --locked --workspace'
# Inside: CARGO_TARGET_DIR (in RAM), CARGO_BUILD_JOBS and MAKEFLAGS (every thread but those of the owner's two cores, or JOBS=N; CPUS=LIST names the processors, CPUS= lifts it). Copy what you need out of
# $CARGO_TARGET_DIR in the same command line. Limits: HIGH=24G MAX=32G SWAP=16G. Stop it: systemctl --user stop UNIT.
set -euo pipefail
[ $# -ge 1 ] || { sed -n 2,7p "$0"; exit 2; }
ram=$(mktemp -d /dev/shm/asscode-build.XXXXXX)
trap 'rm -rf -- "$ram"' EXIT
test "$(findmnt -T "$ram" -n -o FSTYPE)" = tmpfs || { echo "not in RAM: $ram" >&2; exit 1; }
# The owner's two cores (the lowest two, with their second threads) stay free on a computer with 8 cores or more.
if [ -z "${CPUS+set}" ]; then
    CPUS=$(python3 - <<'P'
import glob
cores = sorted({tuple(sorted(int(n) for part in open(f).read().strip().split(',') for n in range(int(part.split('-')[0]), int(part.split('-')[-1]) + 1)))
                for f in glob.glob('/sys/devices/system/cpu/cpu[0-9]*/topology/thread_siblings_list')})
print(','.join(str(n) for n in sorted(n for core in cores[2:] for n in core)) if len(cores) >= 8 else '')
P
)
fi
if [ -n "$CPUS" ]; then count=$(python3 -c 'import sys; print(sum(int(p.split("-")[-1]) - int(p.split("-")[0]) + 1 for p in sys.argv[1].split(",")))' "$CPUS"); else count=$(( ($(nproc) * 3 + 3) / 4 )); fi
jobs=${JOBS:-$count}
unit="asscode-build-$$"
echo "RAM build: unit $unit.scope, output $ram, $jobs jobs" >&2
systemd-run --user --scope --unit="$unit" -q --collect \
    -p MemoryHigh="${HIGH:-24G}" -p MemoryMax="${MAX:-32G}" -p MemorySwapMax="${SWAP:-16G}" -p CPUQuota="$((jobs * 100))%" ${CPUS:+-p AllowedCPUs="$CPUS"} \
    /usr/bin/env CARGO_TARGET_DIR="$ram/target" CARGO_BUILD_JOBS="$jobs" MAKEFLAGS="-j$jobs" \
    /usr/bin/bash -c "$*"
