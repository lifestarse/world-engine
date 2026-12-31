#!/bin/bash
# gate.sh [--install] [--layers-known REASON] [SEED...]: may what is checked out here become main?
#  1. layers.sh            one writer per layer, contracts apart
#     and no new copy of a function that exists (scripts/sym dupes --new; the known ones stand in scripts/copies.txt)
#  2. every test program of the workspace compiles (a part changed and its neighbours do not know: this tells)
#  3. the everyday run of the tests, scripts/test.sh: all but the slow list, the borders (crates/we-invariants) among them
#  4. a person lives two days in a new world of each SEED (scripts/live_day.py), with the release program
# Passed: the tree is written down in .git/we-gate, and only such a tree may become main: the hook that --install lays in
# .git/hooks refuses every other move of main (merge, fast forward, commit, reset). The full test run stays check.sh.
# --layers-known REASON: rule 1 is broken knowingly; the reason is written down with the tree.
# Environment: CARGO as in check.sh. Exit 0 = passed, 1 = not, 2 = refused.
set -uo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." || exit 2
book=$(git rev-parse --path-format=absolute --git-common-dir)/we-gate
if [ "${1-}" = --install ]; then
  hook=$(git rev-parse --path-format=absolute --git-common-dir)/hooks/reference-transaction
  if [ -e "$hook" ] && ! grep -q we-gate "$hook"; then echo "gate.sh: $hook is not mine, nothing done" >&2; exit 2; fi
  cat > "$hook" <<'HOOK'
#!/bin/bash
# we-gate: main moves only to a tree that scripts/gate.sh passed. Laid here by scripts/gate.sh --install.
[ "$1" = prepared ] || exit 0
book=$(git rev-parse --path-format=absolute --git-common-dir)/we-gate
while read -r old new ref; do
  [ "$ref" = refs/heads/main ] || continue
  case $new in *[!0]*) ;; *) continue ;; esac
  [ "$old" = "$new" ] && continue
  tree=$(git rev-parse "$new^{tree}") || exit 1
  [ -e "$book/$tree" ] || { echo "main stays: run scripts/gate.sh on this tree first (tree $tree)" >&2; exit 1; }
done
exit 0
HOOK
  chmod +x "$hook"; echo "gate.sh: main is guarded by $hook"; exit 0
fi
known=
if [ "${1-}" = --layers-known ]; then known=${2:?a reason}; shift 2; fi
[ $# -gt 0 ] || set -- 4301 4302
[ -z "$(git status --porcelain)" ] || { echo "gate.sh: uncommitted changes; the gate passes a tree, so commit first" >&2; exit 2; }
CARGO=${CARGO:-cargo}; tree=$(git rev-parse 'HEAD^{tree}'); rc=0; said=
tell() { said+="$1"$'\n'; echo "== $1"; }
if scripts/layers.sh; then tell "layers: ok"; elif [ -n "$known" ]; then tell "layers: BROKEN, known: $known"; else tell "layers: BROKEN"; rc=1; fi
if scripts/sym dupes --new; then tell "no new copies: ok"; else tell "copies: NEW ONES"; rc=1; fi
CARGO=$CARGO scripts/test.sh; case $? in
  0) tell "all tests compile: ok"; tell "everyday tests: ok" ;;
  2) tell "all tests compile: NO"; rc=1 ;;
  *) tell "all tests compile: ok"; tell "everyday tests: FAILED"; rc=1 ;;
esac
tell "NOT RUN: the slow list and the other stages of scripts/check.sh; they go before a push"
if "$CARGO" build --release -p we-cli; then
  work=$(mktemp -d); we=${CARGO_TARGET_DIR:-target}/release/we
  for seed in "$@"; do
    if python3 scripts/live_day.py "$we" "$work/$seed" "$seed"; then tell "live day, seed $seed: ok"; else tell "live day, seed $seed: FAULTS"; rc=1; fi
  done
  rm -rf "$work"
else tell "the program: does not build"; rc=1; fi
echo; printf '%s' "$said"
if [ $rc = 0 ]; then mkdir -p "$book" && { git log -1 --format='%H %cI %s'; printf '%s' "$said"; } > "$book/$tree" && echo "gate: passed, tree $tree may become main"; else echo "gate: NOT passed"; fi
exit $rc
