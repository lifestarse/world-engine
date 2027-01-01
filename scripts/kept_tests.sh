#!/usr/bin/env bash
# Where test processes keep dear results (planets, trees of life, histories, homes) for each other: crates/we-core/src/kept.rs.
# nextest runs it before the tests (.config/nextest.toml) and hands on what it writes to $NEXTEST_ENV; elsewhere: eval "$(scripts/kept_tests.sh)".
# The results belong to what the tests were built of, the libraries of this workspace: any other build has a directory of its own, and
# the directories of older builds are removed. WE_KEPT_TESTS= (empty) keeps nothing.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
[ "${WE_KEPT_TESTS-unset}" != "" ] || exit 0
target=${CARGO_TARGET_DIR:-target}
case $target in /*) ;; *) target=$PWD/$target ;; esac
# A library built anew has another time to the nanosecond; reading a gigabyte of them took longer than the results are worth.
# The slash: a target dir may be a link to another disk, and find does not go into a link it is given.
build=$(find "$target/" -name 'libwe_*.rlib' -printf '%p %s %T@\n' | sort | sha1sum | cut -c1-16)
# No library found: nothing tells this build from another, so nothing is kept.
[ "$build" != "$(sha1sum </dev/null | cut -c1-16)" ] || exit 0
all=$target/we-kept-tests
mkdir -p "$all/$build"
find "$all" -mindepth 1 -maxdepth 1 ! -name "$build" -mmin +120 -exec rm -rf {} +
printf 'WE_KEPT_TESTS=%s\nWE_KEPT_BUILD=%s\n' "$all/$build" "$build" >> "${NEXTEST_ENV:-/dev/stdout}"
