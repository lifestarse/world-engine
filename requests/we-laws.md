# Requests from we-laws (branch fix/r4-laws-run)

Status: OPEN. This is branch 1, "laws-run", of the plan in design.md, section 15. The contract is DECISIONS.md 72 to 76.

## 1. What this branch does

* New crate `we-laws`: laws, kinds and things are data, the code is only a general kernel. No name of the shipped book
  stands in its source (`tests/no_names.rs`).
* Commit 1: the formula language with units and bands, the library (587 formulas, 34 aliases, 19 groups), the book, things,
  and a verdict with a reason for each row.
* Commit 2: stores in whole grains, laws bound to places, the stepper, events, dates, saves.
* Commit 3: pushes, height, motion, the second law.
* Commit 4: signals that travel, are felt and set off events.
* Commands: `we laws check`, `calc`, `run` (with `--seen-from`) and `why`.
* Data in `laws/`: `library.json`, `book.json`, five things in `things.json`. `GUIDE.md` is for whoever writes files; tests
  check its examples and tables.
* All 87 cases of the prototype are in `crates/we-laws/tests/data/run`; four of them are refused by name (branch 2).
* It touches no world, no save and no golden of the engine. `we_core::math::gamma` is new.

## 2. OPEN: to do before the merge

1. **The repair of the four failures at 12fec34 has not been built or run.** 12fec34 builds, clippy has no warning in we-laws
   and we-cli, and of their tests 927 passed and 4 failed: `a_balloon` and `a_rocket` (tight), `no_names`, and
   `a_run_that_stops_says_when_and_why` in we-cli. The commit after it answers all four.
2. Look first at `a.balloon` (tight): 52 shortest steps were replaced there with the gap `too fast`, and the new rule "stiff"
   (entry 76) was worked out by hand for one of them only. Then `a.rocket` at 90 s and 100 s, and the unit tests of
   `run/step/solve.rs`. Find the cause before an expected value is changed.
3. The tests of the whole workspace have not been run on this branch, only those of we-laws, we-cli and the crate plan.
4. The ten blind descriptions were made before 4fb8273. That commit answers their 4 blocking findings. The trial has not
   been repeated.

## 3. OPEN: for the owner

1. Confirm DECISIONS.md 72 to 76.
2. DONE, accepted by the owner on 2026-12-27: the wider `bands` in `accounts.json`: `a.balloon`, `a.skater`,
   `time.skater`, `life.runner_food_ends`, `life.runner_stops_by_rule` (entry 74); `attack.warming`, `attack.walk_to_fire`, `people.relay_mirror`, `five.camp_fire`,
   `regress.closed_pot` (entry 75; the last was not measured at neighbouring tolerances).
3. Confirm the rule "Who goes by" (entry 75): steps are cut so that nobody passes a sender unheard. The prototype has none.
4. The shipped law `boil` keeps its strict `>`, as in design.md, though the guide advises `>=` for such a rate. It also boils
   about 7 % too little, because it divides by `q`, the heat at 298.15 K.
5. A law that only sends from an outside node over a link sleeps, with a true reason, as in the prototype. Shall it act?

## 4. Left for branch 2 (laws-living)

Each is refused by name with "not in this build yet", except `pass`.

* Counted kinds (`whole`) and chance: `rate`, `draw()`.
* `ask` and `choices`.
* `make`, `join`, `cut`, `end`, `set`, `split`, `put`, and `shapes`.
* Rooms: `in`, `room`, `aboard`, a second input of `sum`. Until then `pass` of a carrier holds nothing back; `check` says so
  in a note.
* Sends to one receiver: `to`, `far`, `of`, `amount`, `says`, and `gets.<carrier>.says`, `.from`, `.back`.
* Groups (`count`), `near`, and a `time_rate` other than 1.
* Bind only what a change touched. Now all laws are bound anew; the result is the same, it only costs time.

## 5. Known to be weak

**Can still be wrong without a gap** (against the rule of the kernel; mend it or let the owner accept it):

1. A stiff rate that a function cuts off, such as `max(0 kg s^-1, ...)`, can be thrown past its aim in a shortest step and stay
   there (entry 73).
2. In a longer step the error estimate vanishes if rate times step is almost exactly 3.414, so a throw can pass untold.
3. A shortest step that is worked out again with held ramps and then found good is not looked at by `instead` in
   `solve.rs`. This is not in DECISIONS.md yet. A small throw of a store that is not stiff (pivot up to 1.5) is not told
   either (entry 76).
4. A narrow pulse over a store that itself changes evenly can be stepped over.
5. If the search for a change runs out of halvings but finds one, an earlier short change can be missed.
6. A node that nearly empties in a shortest step can have a wrong temperature for that step. The books still close.
7. An `if` inside a formula of the library is not looked for. Its jump is told at the end of the step.
8. A reaction that uses heat in a node without a temperature can leave its heat below 0.
9. If only one of two nodes has the word of its height, the work of lifting moved mass is not counted, and nothing says so
   (entry 74).

**Told too late or too roughly:**

10. `check` places nothing. The same flow in two laws, a circle of `instead_of` and a `state` on a stored word are told only
    by `run` and `why`. A reaction whose masses do not balance once its numbers are whole stops the run with an error.
11. Two things that link to each other can never both be placed, and `check` does not say so.
12. `stuck` stops the whole island for that step, also if only one part grows too fast.
13. What is felt of a lasting signal can be a tenth and one step old. Sums and energy taken from it inherit that.
14. The order of `members` in a group of the library changes the hash of the book.

**Speed:** law calls were 8 to 33 % more than in the prototype at 03af33f, at about the same number of steps. The second look
at a shortest step (`instead`) and the copy at each arrival have not been measured.

What the kernel leaves out by design stands in design.md, section 16, and in `laws/GUIDE.md`, section 13.

## 6. OPEN: small findings of the reviews that were not repaired

Line numbers are left out because they move. All tests named here are in `run/step/solve.rs` unless a file is given.

Code:

1. `floor` is accepted in `speed`, `feel` and `pass` of a carrier, in `checks` and in `with_mass`. design.md and the prototype
   allow it only in event rows. `Names` (`book/mod.rs`) and `Inputs` (`run/signal/wave.rs`) do not override `may_jump`.
2. In a `rough` step `too fast` is told from about 10 % growth on, not 40 % as `FAST_PIVOT` and the guide say. Only a gap too many.
3. In a `rough` step the answer with held ramps is never preferred to one that grows on a ramp, though entry 76 says so.
   `too fast` is told each way.
4. A row that settles on its ramp can get a `too fast` that is not needed, if an event changes there. The amount stays right.

Texts:

5. DECISIONS.md 75, "When it is told", point 13 names section 14 of design.md; the rule stands in section 8.
6. DECISIONS.md 76 and the comment of `solve` say that with one stage a row that damps cannot pass its aim. That holds only for
   rates that are linear in the store.
7. `tests/run_cases.rs`, `a_man_at_a_far_ring_sees_the_light_that_falls_on_the_near_one`: the comment and the term
   `0.012 * most` still follow the old rule (a tenth of a tenth of the peak, now 1e-9 of it). The `why` of the bands of this
   case from 1800 s on do too.
8. The comment in `a_row_that_falls_asleep_throws_nothing_else` says that the row ends rightly; by a model x ends at -0.5.

Tests that are missing or too weak:

9. `a_ramp_hides_no_growth_of_the_rate_itself` does not ask for the gap `too fast`, and passes without the second attempt.
10. No test for a step that is `too fast` because of a ramp and calm with held ramps (start 999, +100 s^-1, and +2000 s^-1
    when `a.x>1000`).
11. The pair of rows in `a_slow_row_that_lifts_itself_over_its_threshold_goes_on` never reaches the second attempt.
12. No test for `instead` where one stage has no answer, for a strict threshold far from the aim (`a.x>-5`), or for a dated row.
13. `a_row_that_falls_asleep_throws_nothing_else` does not check x. The `sqrt` case in
    `a_stiff_row_without_a_ramp_is_not_thrown_past_its_threshold` checks only the gap; by a model x ends below its threshold.
14. `too fast` and `stuck` are tested only at the shortest step of 1 ms, not at the 1 s after `budget`.
