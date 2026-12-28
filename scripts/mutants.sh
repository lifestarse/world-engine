#!/bin/bash
# mutants.sh [BASE] : do the tests notice when the lines changed since BASE (default main) are broken on purpose?
# Mutates only those lines; for each mutant it runs only the unit tests of the changed crate and we-invariants.
# Works in a throwaway worktree of HEAD (commit first). Exit 0 = no important survivor, 1 = there are some,
# 2 = the tests fail before anything is broken (then every mutant would count as caught) or the tool failed.
# A survivor outside IMPORTANT is only listed: do not mend everything, only money and stocks, physics, body, demography.
# Environment: CARGO (e.g. /mnt/D/we-wt/wecargo), CARGO_TARGET_DIR, MUT_TIMEOUT (s, 60), MUT_MAX (150), INV, IMPORTANT.
set -uo pipefail
BASE=${1:-main}; CARGO=${CARGO:-cargo}; INV=${INV:-we-invariants}; MAX=${MUT_MAX:-150}
IMPORTANT=${IMPORTANT:-'^crates/(we-laws|we-body|we-hazards|we-environ|we-planet)/|money|purse|trade|market|stock|store|ledger|effect|transfer|estate|food|water|fire|birth|death|demograph|population|family|migrat'}
root=$(git rev-parse --show-toplevel) || exit 2; cd "$root" || exit 2
[ -n "$(git status --porcelain -- crates)" ] && { echo "mutants: uncommitted changes in crates/ are not tested; commit first" >&2; exit 2; }
base=$(git merge-base "$BASE" HEAD) || exit 2
out=${MUT_OUT:-$(mktemp -d)}; mkdir -p "$out"; tree=$(mktemp -d)/tree
git diff "$base" HEAD -- '*.rs' > "$out/change.diff"
git worktree add -q --detach "$tree" HEAD || exit 2
trap 'cd "$root"; git worktree remove --force "$tree"' EXIT
cd "$tree" || exit 2
"$CARGO" mutants --list --in-diff "$out/change.diff" > "$out/list.txt" || exit 2
n=$(grep -c . "$out/list.txt"); echo "mutants: $n in the lines changed since $(git rev-parse --short "$base")"
[ "$n" = 0 ] && exit 0
pk=$(sed -nE 's#^crates/([^/]+)/.*#\1#p' "$out/list.txt" | sort -u); inv=; expr='kind(lib)'
[ -d "crates/$INV" ] && { inv=$INV; expr="kind(lib) or package($INV)"; } || echo "mutants: no crate $INV here, only unit tests judge"
# cargo-mutants tests the unbroken code WITHOUT the invariants, so that is done here for the whole set.
args=(); for p in $pk $inv; do args+=(-p "$p"); done
"$CARGO" nextest run "${args[@]}" -E "$expr" > "$out/before.log" 2>&1 || { echo "mutants: the tests fail before anything is broken, see $out/before.log" >&2; exit 2; }
shard=(); [ "$n" -gt "$MAX" ] && { k=$(( (n + MAX - 1) / MAX )); shard=(--shard "0/$k" --sharding round-robin); echo "mutants: over $MAX, only every ${k}th is tested; the rest is NOT tested"; }
"$CARGO" mutants --in-place --in-diff "$out/change.diff" --baseline skip --test-tool nextest \
  --test-package "$(echo $pk $inv | tr ' ' ',')" --timeout "${MUT_TIMEOUT:-60}" --build-timeout 600 \
  "${shard[@]}" -o "$out" -- -E "$expr" > "$out/run.log" 2>&1
rc=$?; tail -1 "$out/run.log"
case $rc in 0|2|3) ;; *) echo "mutants: the tool failed ($rc), see $out/run.log" >&2; exit 2 ;; esac
m="$out/mutants.out/missed.txt"
echo "== survivors that matter"; grep -E "$IMPORTANT" "$m" && bad=1 || { bad=0; echo none; }
echo "== other survivors: $(grep -vcE "$IMPORTANT" "$m") (in $m)"
exit $bad
