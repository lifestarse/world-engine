# world-engine — instructions for agents

## Git
- The owner said in chat (2026-12-21): "commits are allowed without any permission". Local commits in this repository need no confirmation: commit after every meaningful, verified step (one crate / one fix = one commit, message says what and whether it was verified).
- Never push, force-push, rewrite history or delete branches/tags without asking the owner.
- Commit only the paths you changed (git commit -- <paths>); other agents may be working in parallel. If git reports index.lock, wait a few seconds and retry.

## Build
- Use your own CARGO_TARGET_DIR (under ~/.cache/we-target/, which may be a link to /mnt/D/we-target/). /home is small: do not create new large target dirs elsewhere.
