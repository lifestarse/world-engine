#!/usr/bin/env bash
# Stands in for cargo in tests/check_script.rs: logs its CI and CARGO values and its arguments, one
# line per call, to $FAKE_CARGO_LOG, and fails when the arguments contain $FAKE_CARGO_FAIL (if that
# is not empty).
# $FAKE_CARGO_ENV_LOG, if set, gets two more lines per call: the working directory and CARGO_TARGET_DIR.
# The $FAKE_CARGO_FAIL line stays last: it sets the exit code.
echo "CI=${CI-} CARGO=${CARGO-} $*" >> "$FAKE_CARGO_LOG"
[ -z "${FAKE_CARGO_ENV_LOG-}" ] || printf '%s\n' "$PWD" "${CARGO_TARGET_DIR-}" >> "$FAKE_CARGO_ENV_LOG"
[ -z "${FAKE_CARGO_FAIL-}" ] || [[ "$*" != *"$FAKE_CARGO_FAIL"* ]]
