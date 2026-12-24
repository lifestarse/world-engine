#!/usr/bin/env bash
# Stands in for cargo in tests/check_script.rs: logs its CI value and arguments, one line per call,
# to $FAKE_CARGO_LOG, and fails when the arguments contain $FAKE_CARGO_FAIL (if that is not empty).
echo "CI=${CI-} CARGO=${CARGO-} $*" >> "$FAKE_CARGO_LOG"
[ -z "${FAKE_CARGO_FAIL-}" ] || [[ "$*" != *"$FAKE_CARGO_FAIL"* ]]
