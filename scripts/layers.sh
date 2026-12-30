#!/bin/bash
# layers.sh [BRANCH] [BASE]: may this branch go on, and may it be merged? (rules: CLAUDE.md, "Layers")
#  There is one branch (CLAUDE.md): no other unmerged branch with a worktree has changed the same crate since the two parted.
# Exit 0 = clean, 1 = a rule is broken. It only reads.
B=${1:-$(git branch --show-current)}; M=${2:-main}; rc=0
layers() { git diff --name-only "$1" "$2" -- crates laws | sed -E 's#^(crates/[^/]+|laws)/.*#\1#' | sort -u; }
while read -r o; do
  [ "$o" = "$B" ] && continue; [ "$o" = "$M" ] && continue
  git merge-base --is-ancestor "$o" "$M" && continue          # merged already
  git merge-base --is-ancestor "$o" "$B" && continue          # contained in this branch
  p=$(git merge-base "$B" "$o") || continue
  both=$(comm -12 <(layers "$p" "$B") <(layers "$p" "$o") | tr '\n' ' ')
  [ -n "$both" ] && { echo "TWO WRITERS: $B and $o both change: $both"; rc=1; }
done < <(git worktree list --porcelain | sed -n 's#^branch refs/heads/##p')
[ $rc = 0 ] && echo "layers: $B is clean"
exit $rc
