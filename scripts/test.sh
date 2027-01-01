#!/usr/bin/env bash
# The everyday test run: builds the test programs, runs them where they lie, and tells the longest and what was NOT run.
# Usage: scripts/test.sh [--slow] [--alone] [cargo selection: -p we-sim -p we-world ...]      (no selection: the whole workspace)
#   without --slow   all but the slow list (.config/nextest.toml, profile `slow`)
#   --slow           the slow list alone; it goes before a push and is a stage of scripts/check.sh
#   --alone          no build of this machine goes on beside the run (to measure how long it takes)
# Two ways of running, for every test must stay one test and no world should be made twice:
#   - programs whose tests share one thing they made in memory (ONE_PROCESS below) run as one process each;
#   - all others run by nextest, a process for each test.
# Environment: CARGO (default: the memory-capped wecargo of this machine if it is there, else cargo), CARGO_TARGET_DIR, WE_TEST_JOBS,
#   WE_TEST_MEMORY (default 18G for the whole workspace, 5G for a selection). Doc tests are not here: `cargo test --doc` is in scripts/check.sh.
# The red tests are told in three parts: new, known (scripts/known_red.txt, which hides nothing), cured (then their line goes out of the list).
# Exit code: 0 all passed, 1 some failed or the list is out of date, 2 nothing was run (it does not build, a wrong call).
set -uo pipefail

# Programs whose tests share what they made (a OnceLock), as "package::program" of nextest; a package's own unit tests have its bare name.
ONE_PROCESS="we-invariants::borders we-planet we-sky::all we-laws::all"

unset CDPATH
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." || exit 2
[ -z "${WE_BLESS+set}" ] || { echo "test.sh: WE_BLESS is set; a test run never blesses" >&2; exit 2; }
export CI=1
wecargo=/mnt/D/we-wt/wecargo slot=/mnt/D/we-wt/.locks/slot1
CARGO=${CARGO:-$([ -x $wecargo ] && echo $wecargo || echo cargo)}
profile=default alone=0
while :; do
  case ${1-} in
    --slow) profile=slow ;;
    --alone) alone=1 ;;
    *) break ;;
  esac
  shift
done
if [ $# -gt 0 ]; then select=("$@") memory=${WE_TEST_MEMORY:-5G}; else select=(--workspace) memory=${WE_TEST_MEMORY:-18G}; fi
jobs=${WE_TEST_JOBS:-$(nproc)}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target}
out=$CARGO_TARGET_DIR/we-tests
mkdir -p "$out"; rm -f "$out"/*

began=$SECONDS
if ! "$CARGO" nextest list --locked "${select[@]}" --list-type binaries-only --message-format json > "$out/programs.json" 2> "$out/build.log"; then
  grep -E '^(error|wecargo)' -A6 "$out/build.log" | head -60
  echo "test.sh: the tests do not build, nothing was run; the whole log: $out/build.log" >&2
  exit 2
fi
cargo metadata --format-version 1 --all-features --locked > "$out/metadata.json" 2>/dev/null || exit 2
built=$((SECONDS - began))

# The build above stood in wecargo's queue; the run stands in it only with --alone, else it would hold up every build beside it. It waits
# up to 15 minutes for the memory it may use at most.
if [ $alone = 1 ] && [ -e $slot ]; then exec 9>$slot; flock 9; fi
need=$(( ${memory%G} * 1024 ))
for i in $(seq 1 90); do
  [ "$(awk '/MemAvailable/{print int($2/1024)}' /proc/meminfo)" -ge $need ] && break
  [ "$i" = 1 ] && echo "test.sh: waiting for $memory of free memory" >&2
  sleep 10
done
cap=()
if command -v systemd-run >/dev/null && [ -d /run/systemd/system ]; then cap=(systemd-run --scope -q -p MemoryMax="$memory" -p MemorySwapMax=0); fi

export WE_TEST_OUT=$out WE_TEST_ONE="$ONE_PROCESS" WE_TEST_PROFILE=$profile WE_TEST_JOBS=$jobs
began=$SECONDS
"${cap[@]}" python3 -I scripts/test_run.py
rc=$?
echo "building $built s, running $((SECONDS - began)) s"
exit $rc
