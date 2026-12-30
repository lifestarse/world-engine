# world-engine — instructions for agents

## Git
- The owner said in chat (2026-12-21): "commits are allowed without any permission". Local commits in this repository need no confirmation: commit after every meaningful, verified step (one crate / one fix = one commit, message says what and whether it was verified).
- Never push, force-push, rewrite history or delete branches/tags without asking the owner.
- Commit only the paths you changed (git commit -- <paths>); other agents may be working in parallel. If git reports index.lock, wait a few seconds and retry.

## Build
- The full check run is `scripts/check.sh` (default suite, nbody, #[ignore]d tests, release goldens); there is no CI service. It never blesses goldens and refuses to run with WE_BLESS set. Set `CARGO=<wrapper>` to run it through a cargo wrapper; name stages (`scripts/check.sh release-goldens`) to run a part.
- Use your own CARGO_TARGET_DIR (under ~/.cache/we-target/, which may be a link to /mnt/D/we-target/). /home is small: do not create new large target dirs elsewhere.

## Layers (owner, 2026-12-28)
- **One branch (owner, 2026-12-30).** Create no branches and no worktrees with branches of their own, also not for agents. All work goes on `feat/r16-universe`; when `main` has taken it in, on `main` alone. The write gate refuses every other branch.
- **Contracts are frozen.** Shared types and signatures (`crates/we-contracts`) change only when it was said first (`scripts/sym claim contracts "what and why"`), in a commit of their own BEFORE the implementation. That commit compiles: it only adds, or it also carries the mechanical change of the callers.
- **One writer per layer.** Two agents at the same time only on crates that do not overlap.
- **One function, one place.** Look before you write: `scripts/sym search <English words>`. A new public name in we-core or we-contracts is booked first: `scripts/sym claim NAME "what it does"`. The write gate (a hook on Edit and Write, and a pre-commit hook laid by `scripts/sym --install`) refuses a copy of what exists, a frozen contract and a crate another branch is writing; it says where the original is. Do what it says; write code with Edit and Write, not by a shell. Two alike on purpose: `scripts/sym allow A B "why"`. Known copies that wait for joining: `scripts/copies.txt`. A change of the gate itself: `scripts/sym_test.py`.
- **Data, not code.** Formulas, substances, epochs, magic and economic rules are data with checked units (`laws/`), not `if`s in we-sim or we-world.
- **Invariants stand at every border** and run in seconds: closed stocks (what A pays B gets), mass and energy from nowhere = 0, other planets give no NaN, no negative values and no hang, one seed = one hash, a town does not die out over a long skip. A branch that breaks an invariant of another layer is not merged; the branch is mended, not the other layer.
