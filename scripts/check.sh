#!/usr/bin/env bash
# The full test run of this repository. There is no CI service, so this script is the test gate:
# a CI job, or a person before a release, runs it and needs exit code 0. It runs tests only: the
# `cargo fmt --check` and `cargo clippy` steps of ARCHITECTURE.md 11 are not part of it, so a green
# run says nothing about formatting or lints.
#
# Usage: scripts/check.sh [stage...]        (no stage: all of them, in this order)
#   default          every default test of the workspace (test profile, goldens included). Two we-acts
#                    tests pass unchecked without corpora from outside this repository; the summary
#                    then says so
#   nbody            we-astro with its `nbody` feature named on the command line (test builds also turn
#                    it on through a self dev-dependency; this stage does not rely on that)
#   ignored          every #[ignore] test, in release: the slow sweeps and the wall-clock targets; it
#                    names the `nbody` feature too
#   release-goldens  the json goldens of we-world in the release profile, against the same files as the
#                    `default` stage (ARCHITECTURE.md 11.6: debug and release must agree); frozen
#                    vectors in other crates run in the test profile only
#
# Environment:
#   CARGO     the cargo to run, one path without arguments (default: cargo). A wrapper that takes
#             the same arguments works, e.g. one that limits memory or parallel builds. A relative
#             path is taken from the caller's directory; a bare name is looked up in PATH.
#   CARGO_TARGET_DIR  as for cargo; a relative path is taken from the caller's directory.
#   WE_BLESS  must be unset: a check run compares goldens and never writes them.
#
# A failed stage does not stop the later ones. Exit code: 0 all passed, 1 a stage failed, 2 refused.
set -uo pipefail

ALL=(default nbody ignored release-goldens)

if [ -n "${WE_BLESS+set}" ]; then
  echo "check.sh: WE_BLESS is set ('$WE_BLESS'): a check run never blesses goldens; unset it" >&2
  exit 2
fi
# The test harness refuses any WE_BLESS under CI as well (bless_decision in we-world tests/common).
export CI=1

CARGO=${CARGO:-cargo}
case $CARGO in
  /*) ;;
  */*) CARGO=$PWD/$CARGO ;; # the cd below would break a path relative to the caller's directory
esac
case ${CARGO_TARGET_DIR-} in
  ''|/*) ;;
  *) export CARGO_TARGET_DIR=$PWD/$CARGO_TARGET_DIR ;; # same reason
esac
export -n CARGO # for this script only: cargo gives an inherited CARGO to build scripts and tests
if ! command -v -- "$CARGO" >/dev/null; then
  echo "check.sh: no such cargo: '$CARGO'" >&2
  exit 2
fi

[ $# -gt 0 ] || set -- "${ALL[@]}"
for stage in "$@"; do
  known=0
  for s in "${ALL[@]}"; do
    if [ "$s" = "$stage" ]; then known=1; fi # whole names: "nbody ignored" in one argument is no stage
  done
  if [ $known -eq 0 ]; then
    echo "check.sh: unknown stage '$stage' (stages: ${ALL[*]})" >&2
    exit 2
  fi
done

unset CDPATH # it would send `cd scripts/..` to another directory that has a scripts/
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." || exit 2

rc=0
cargo_test() {
  echo "+ $CARGO test $*"
  "$CARGO" test "$@" || rc=1
}

# The files the *_on_reference_corpora tests (crates/we-acts/src/tests/grasp_coverage_lowering.rs) read. Those tests return
# early when one is missing, and cargo counts them as passed.
CORPORA=../books/ryu-an/engine/sim/acts/data/sources
missing_corpora() {
  local f
  for f in vn_pred_prims.tsv verbnet.json atus.tsv compendium.tsv; do
    [ -r "$CORPORA/$f" ] || printf ' %s' "$f"
  done
}

summary=()
failed=0
for stage in "$@"; do
  echo "== $stage"
  rc=0
  note=
  start=$SECONDS
  case $stage in
    default)
      cargo_test --workspace --no-fail-fast
      missing=$(missing_corpora)
      [ -z "$missing" ] || note="NOT CHECKED in full: we-acts *_on_reference_corpora, not in $PWD/$CORPORA:$missing"
      ;;
    nbody)
      cargo_test -p we-astro --features nbody --no-fail-fast
      ;;
    ignored)
      # --tests: `--ignored` would otherwise also compile the `ignore` code blocks of the docs.
      # nbody is named because verify_planets_full_spec is behind it (no reliance on the self dev-dependency).
      cargo_test --release --workspace --features we-astro/nbody --tests --no-fail-fast -- --ignored
      ;;
    release-goldens)
      cargo_test --release -p we-world --no-fail-fast \
        --test genesis_full --test stage_env --test golden_matrix --test golden_log
      ;;
    *)
      echo "check.sh: stage '$stage' is listed in ALL but has no command" >&2
      rc=1
      ;;
  esac
  if [ $rc -eq 0 ]; then verdict=ok; else verdict=FAILED; failed=1; fi
  summary+=("$stage: $verdict ($((SECONDS - start)) s)")
  [ -z "$note" ] || summary+=("  $note")
done

echo "== summary"
printf '%s\n' "${summary[@]}"
exit $failed
