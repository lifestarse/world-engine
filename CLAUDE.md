# world-engine

The rules of work stand here and nowhere else (owner). A text that disagrees is out of date: mend it. Add no rule without the owner's word.

## Work
1. **One tree:** branch `main`, this folder. No branches, worktrees or copies. Only to prove that a test catches a spoiled law: a copy in /mnt/D/we-target/<name>-proof, deleted in the same task.
2. **At most two agents write at once**, on different crates. Reading is free.
3. **The main session commits, agents do not.** One checked piece = one small commit of its own paths; the message says what was not checked.
4. **Only on the owner's word:** push, rewriting history, deleting branches or tags, the full test run (`scripts/check.sh`, `scripts/test.sh` without a selection).
5. **Build only through `/mnt/D/we-wt/wecargo`**, into no other target dirs than these:
   - after an edit: `env -u CARGO_TARGET_DIR /mnt/D/we-wt/wecargo check --locked -p we-cli`
   - piece finished, its few tests: `CARGO_TARGET_DIR=/mnt/D/we-target/main-tests/target /mnt/D/we-wt/wecargo nextest run --locked -p <crate> -E 'test(<name>)'`
   - the program: `/mnt/D/we-wt/wecargo build --locked --profile quick -p we-cli` -> /root/.cache/we-quick/quick/we
6. **Tests are not weakened or hidden**, goldens not blessed to get a green run.

## Layers
7. **One law, one place.** `scripts/sym search <English words>` before writing a function. Write code with Edit and Write, so that the write gate sees it, and do what it says. `crates/we-contracts` is frozen: `scripts/sym claim contracts "why"`, then a commit of its own that compiles, before what needs it.
8. **Data, not code:** formulas, substances and rules of the world lie in `laws/` with checked units, not in `if`s.
9. **Nothing for free:** every gain names who pays; mass, energy, goods and money close.
10. **One seed = one world**, however time is cut, saved or replayed. Other planets give no NaN, no negative values and no hang; a town does not die out over a long skip. What breaks 9 or 10 is not committed.
