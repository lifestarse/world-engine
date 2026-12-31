# world-engine — instructions for agents

The rules of work stand in this file and nowhere else (owner, 2026-12-31). Where an agent's instruction, a memory note or an older text says otherwise, this file holds; mend the other text, do not add a new one.

## Work (owner, 2026-12-31)
- **One tree.** All work goes on `main`, in this folder. No branches, no worktrees, no copies of the tree, also not for agents. The one exception: a law spoiled on purpose to prove that a test catches it. That copy lies in /mnt/D/we-target/<name>-proof, serves one check, gets no mends and is deleted in the same task.
- **At most two agents write at a time**, on crates that do not overlap. Reading is not limited.
- **The main session commits, agents do not.** It needs no permission for local commits. One finished, checked piece = one small commit of its own paths (`git commit -- <paths>`); the message says what was verified and what was not. Do not gather a day's work into one commit.
- **Never** push, force-push, rewrite history or delete branches and tags without the owner's word.
- **After an edit:** `env -u CARGO_TARGET_DIR /mnt/D/we-wt/wecargo check --locked -p we-cli`, nothing more. The tree must build after every step.
- **When a piece is finished:** the few tests of that change, by name: `CARGO_TARGET_DIR=/mnt/D/we-target/main-tests/target /mnt/D/we-wt/wecargo nextest run --locked -p <crate> -E 'test(<name>)'`.
- **The full run (`scripts/test.sh` without a selection, `scripts/check.sh`) only on the owner's word**, for the main session too. `scripts/check.sh` never blesses goldens and refuses to run with WE_BLESS set.
- **Builds only through `/mnt/D/we-wt/wecargo`**, never plain cargo: two at a time on the whole machine, the others wait in its queue. Tests have one target dir, the one above; the everyday program is `wecargo build --locked --profile quick -p we-cli` -> /root/.cache/we-quick/quick/we. Make no other target dirs.

## Layers (owner, 2026-12-28)
- **Contracts are frozen.** Shared types and signatures (`crates/we-contracts`) change only when it was said first (`scripts/sym claim contracts "what and why"`), in a commit of their own BEFORE the implementation. That commit compiles: it only adds, or it also carries the mechanical change of the callers.
- **One function, one place.** Look before you write: `scripts/sym search <English words>`. A new public name in we-core or we-contracts is booked first: `scripts/sym claim NAME "what it does"`. The write gate (a hook on Edit and Write, and a pre-commit hook laid by `scripts/sym --install`) refuses a copy of what exists, a frozen contract and a crate somebody else is writing; it says where the original is. Do what it says; write code with Edit and Write, not by a shell. Two alike on purpose: `scripts/sym allow A B "why"`. Known copies that wait for joining: `scripts/copies.txt`. A change of the gate itself: `scripts/sym_test.py`.
- **Data, not code.** Formulas, substances, epochs, magic and economic rules are data with checked units (`laws/`), not `if`s in we-sim or we-world.
- **Invariants stand at every border** and run in seconds: closed stocks (what A pays B gets), mass and energy from nowhere = 0, other planets give no NaN, no negative values and no hang, one seed = one hash, a town does not die out over a long skip. A piece that breaks an invariant of another layer is not committed; the piece is mended, not the other layer.
