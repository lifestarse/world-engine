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

## 2. State of the tests, and what is OPEN before the merge

Built and tested at 91b8282: all tests of we-laws and we-cli, 962 passed, 0 failed, 0 ignored.

The whole workspace was tested once at 91b8282: 5058 passed, 1 failed, 3 ignored. The one that failed was `architecture_lists_every_column` in
we-planet: it read the names in the new section 3.2 of ARCHITECTURE.md as planet columns. It now stops at the next heading of any
level. That mend has not been built yet; the whole workspace must be tested once more (OPEN, point 1).

* Clippy (all targets) and build of we-laws and we-cli at 91b8282: no warning in either. Two old warnings stand in we-contracts
  and we-perception.
* The tests of we-core passed at 9388c90 or later; the crate has not changed since 9388c90. The crate plan (`workspace` in we-world)
  passed at 9388c90.
* A check with faults put in on purpose, and with the program itself, was made at 610208f. It found each part proved but two: a rate
  that is flat at the start of a shortest step and cut off within it (now `stopped`, entry 76), and that `carriers` in
  `run/step/solve.rs` counts stuff. For that `a_crumb_that_is_filled_with_hot_stuff_is_no_gap` now runs without motion too; at 91b8282
  one test was seen to fail if stuff is left out.

**Built and run at 7df1b73** (we-laws and we-cli, all targets): no new warning in clippy or build; 955 tests passed, 3 failed. All three get a
`too fast` that is not due, from `turned_back` in `run/step/solve.rs`:

* `an_empty_node_with_a_drag_is_filled_from_a_moving_one_without_a_gap` (`run/step/impulse.rs`): the mass of the node grows from 0 in the
  same ms, so the drag, 0 at the start, seems to turn the speed back.
* `a_tank_that_empties_in_a_few_ms_does_not_get_stuck` (`run/step/post.rs`, 100 K, 1 W K^-1): heat and mass go together, but the look back
  changes the heat alone, over a mass of nearly 0, and to a heat below 0.
* `life_runner_stops_by_rule` (`tests/run_cases.rs`, tight): the push fades on its ramp near the threshold of `food`. The look back
  leaves the ramp out, so the push is whole again and seems to turn the speed round.

Mended in 91b8282, where all three pass (entry 76). For the first two the look back tries one stage once more with all other stores as they
are at the end (`one_stage`); for the third it asks with the ramps of the other stores too (`on_ramps`). Four new tests in
`run/step/solve.rs`. Known limit: a drag that grows with the square of the speed can still be told as `too fast` when a node is filled
from nothing.

**Changed after e722293:**

* A rate that is flat on both sides of its aim stood still far from it without a gap. Running the program showed it, also for a sledge that dry
  friction should hold. `turned_back` in `run/step/solve.rs` answers it (entry 76), with four new tests. Only a model of one store has
  been run. If a test fails, look first at what takes steps of 1 ms with a large error (friction, impacts, `a.balloon`,
  `a.rocket`): it could now get `too fast`. Find the cause before an expected value is changed.

**What `stopped` still tells too often:** a giver of heat below about 1 K counts as a cut that is told: a gap too many at most.

**What changed between 9388c90 and 610208f** (all of it is in the runs at 610208f):

* A stiff rate that a function cuts off is not thrown past its aim: the rule `cut` in `run/step/solve.rs` (entry 76). It takes the
  straight line of a speed or a heat with the stuff and the inertias of the end of the step, so a node that is filled from next to
  nothing gets no false `too fast`. Heat of meeting that the solver finds below 0 no longer keeps an empty node empty (`only_warms` in
  `run/step/post.rs`).
* The owner decided on 2026-12-27 to change the calculation (entry 74, "Binding", point 2). Mass goes between two nodes only
  if both have a height or neither has one; else the law does nothing there, `why` lists the word and `run` tells the gap
  `no word <node> <word>`. The key `unbooked` that was there for a moment is gone.
* A lift whose payer `by` is the height of the node that gives counts as unpaid (gap `lift`), because it would pay itself (entry 74, same point;
  test `a_store_does_not_pay_for_a_lift_into_itself`).
* The shipped dam now has `z` = 39 m, so the fall of its soil is counted: 7.47e8 J in 24 hours. The river gets warmer by at most 0.0004 K;
  water, soil, sill and width stay as they were.
* Nine recorded cases get the height that they lack (`given` in `accounts.json`). Numbers move in `five.dam`, `a.balloon` and `a.rocket`
  only. The new ones are from a copy of kernel.py with only this rule changed. The band of 400 J of `~out.E.height` in
  `a.balloon` is worked out from that of the oxygen, not measured.
* Whoever wrote a thing with `z` at only one of two nodes between which mass goes must give it to the other one too, or to neither. That
  holds also for a node with `z` for the sake of signals, such as a fire beside an air without `z`.

OPEN:

1. Run the tests of the whole workspace once more, at the commit that is to be merged.
2. No test fails when `on_ramps` alone is switched off; only with `one_stage` off too does `life_runner_stops_by_rule` fail.
3. The ten blind descriptions were made before 4fb8273. That commit answers their 4 blocking findings. The trial has not
   been repeated.

## 3. OPEN: for the owner

1. Confirm DECISIONS.md 72 to 76. Only the wider `bands` of point 2 are accepted so far.
2. DONE, accepted by the owner on 2026-12-27: the wider `bands` in `accounts.json`: `a.balloon`, `a.skater`,
   `time.skater`, `life.runner_food_ends`, `life.runner_stops_by_rule` (entry 74); `attack.warming`, `attack.walk_to_fire`, `people.relay_mirror`, `five.camp_fire`,
   `regress.closed_pot` (entry 75; the last was not measured at neighbouring tolerances).
3. Confirm the rule "Who goes by" (entry 75): steps are cut so that nobody passes a sender unheard. The prototype has none.
4. The shipped law `boil` keeps its strict `>`, as in design.md, though the guide advises `>=` for such a rate. It also boils
   about 7 % too little, because it divides by `q`, the heat at 298.15 K.
5. A law that only sends from an outside node over a link sleeps, with a true reason, as in the prototype. Shall it act?
6. Accept or reject each of the points 1 to 8 of section 5, "Can still be wrong without a gap". None is accepted yet.
7. DONE, decided by the owner on 2026-12-27: mass whose height is known at only one of two nodes does not move, and that is a gap
   (entry 74, "Binding", point 2).

## 4. Left for branch 2 (laws-living)

Each is refused by name with "not in this build yet", except `pass`.

* Counted kinds (`whole`) and chance: `rate`, `draw()`.
* `ask` and `choices`.
* `make`, `join`, `cut`, `end`, `set`, `split`, `put`, and `shapes`.
* Rooms: `in`, `room`, `aboard`, a second input of `sum`. Until then `pass` of a carrier holds nothing back; `check` says so
  in a note.
* Sends to one receiver: `to`, `far`, `of`, `amount`, `says`, and `gets.<carrier>.says`, `.from`, `.back`.
* Groups (`count`), `near`, and a `time_rate` other than 1.
* DONE in part 1 of laws-all (DECISIONS.md 77): bind only what a change touched.

## 5. Known to be weak

**Can still be wrong without a gap** (against the rule of the kernel; mend it or let the owner accept it):

1. A rate that is cut off within a shortest step but keeps more than 1 % of itself in the same direction, or whose cut hangs only on
   another store, can still pass its aim (entry 73). A rate that turns round no longer does (`turned_back`, entry 76).
2. In a longer step the error estimate vanishes if rate times step is almost exactly 3.414, so a throw can pass untold, also
   that of a rate that a function cuts off. In a shortest step such a cut on a speed or a heat can be missed if the mass of the node
   changes much in the same ms (entry 76).
3. A shortest step that is worked out again with held ramps and then found good is not looked at by `instead` in
   `solve.rs`. This is not in DECISIONS.md yet. A small throw of a store that is not stiff (pivot up to 1.5) is not told
   either (entry 76).
4. A narrow pulse over a store that itself changes evenly can be stepped over.
5. If the search for a change runs out of halvings but finds one, an earlier short change can be missed.
6. A node that nearly empties in a shortest step can have a wrong temperature for that step. The books still close.
7. An `if` inside a formula of the library is not looked for. Its jump is told at the end of the step.
8. A reaction that uses heat in a node without a temperature can leave its heat below 0.

Found at 7df1b73, OPEN for parts 2 to 6 of plan-laws-all.md: `guide_stays` of the guide with a `guide_creep` of 0.0001 m/s moves at 2.8e-4
to 2.9e-4 m/s from 10 ms to 1024 ms, not at 6.7e-5, and nothing is told until 1024 ms. Then comes `too fast`, and the speed is right from
1025 ms on. The guide says that the speed is right all the same; that is not so in this first second. With 0.01 and 0.001 it is right at 1 s.

Found at 91b8282, OPEN: the fit of `blast.peak_overpressure` holds only from a scaled distance of about 0.05 on. The library says so in words,
not as a range, so nothing is told below it. The stone seen from 30 m (`--seen-from 30m`) lies there, by an estimate at about 0.03.

**Told too late or too roughly:**

9. That a law does nothing because only one of two nodes has a height is told by `run` and `why`; `check` places nothing and does not
   see it (entry 74). Mass from or to `w` has no height at all.
10. `check` places nothing. The same flow in two laws, a circle of `instead_of` and a `state` on a stored word are told only
    by `run` and `why`. A reaction whose masses do not balance once its numbers are whole stops the run with an error.
11. Two things that link to each other can never both be placed, and `check` does not say so.
12. `stuck` stops the whole island for that step, also if only one part grows too fast.
13. What is felt of a lasting signal can be a tenth and one step old. Sums and energy taken from it inherit that.
14. The order of `members` in a group of the library changes the hash of the book.

**Speed**, measured at 91b8282 with `cargo run --release -p we-laws --example speed` (shortest of 5 runs; whether the
machine was idle was not noted, a second start gave the same within 3 %). The calls of the prototype were counted before the dam got `z`:

| Thing | Run | Steps | Law calls | Calls in the prototype | Per call | Per step |
|---|---|---|---|---|---|---|
| dam, 24 hours | 139.7 ms | 1549 | 62003 | 46636 (+33 %) | 2254 ns | 90.2 us |
| stone, 60 seconds | 4.59 ms | 238 | 4634 | 4195 (+10 %) | 989 ns | 19.3 us |
| long river, 163 nodes, 2 hours | 117.9 ms | 757 | 24882 | 18765 (+33 %) | 4737 ns | 155.7 us |

The time per call holds everything: solving, posting and the search for conditions too. design.md, section 12, estimated about
25 ms for the dam and 2 ms for the stone, so the kernel is about 6 and 2 times slower than that. What the second look at a
shortest step (`instead`, `turned_back`, `stopped`) and the copy at each arrival cost by themselves has not been measured.

What the kernel leaves out by design stands in design.md, section 16, and in `laws/GUIDE.md`, section 13.

## 6. OPEN: small findings of the reviews that were not repaired

Line numbers are left out because they move. All tests named here are in `run/step/solve/tests.rs` unless a file is given (`solve.rs` was split on 2026-12-27: `method`, `clock`, `past_aim`, `amounts`, `factors`).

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

## 7. Branch laws-all: the state of its parts

### Part 1: bind only what changed; steps that touch only their own stores

* DONE, built and tested at 037aea7. The contract is DECISIONS.md 77. The form of a save is now 4.
* Clippy and build (we-laws and we-cli, all targets): no warning in either; the two old ones stand in we-contracts and we-perception.
* Tests: we-laws 852 passed, we-cli 163 passed, 0 failed, 0 ignored. The slowest test file takes 15 s. The whole workspace was not run.
* No bit moved: `run_prints` with its `prints.json` passes on the source of 898c1bf too, so the digests are really those of before.
  The nine cases that have inputs or openings by hand and can run (left out of `prints.json`) gave the same digests in both builds, tried by hand.
* Idle nodes, optimised build, shortest of 60:

| Idle nodes | A hand, before | now | A minute of run, before | now | One thing more, before | now | Placing all, before | now |
|---|---|---|---|---|---|---|---|---|
| 100 | 80 us | 3.7 us | 21 us | 8.3 us | 1.9 ms | 0.11 ms | 2.0 ms | 2.5 ms |
| 10,000 | 8.1 ms | 3.9 us | 402 us | 8.4 us | 272 ms | 0.27 ms | 9.35 s | 0.26 s |

* Speed, example `speed`, before (898c1bf) and now in turn, 8 starts each, shortest times. Steps and calls are the same:

| Thing | Run before | now | Placing before | now |
|---|---|---|---|---|
| dam, 24 hours | 139.6 ms | 141.3 ms (+1 %) | 2.9 ms | 5.3 ms |
| stone, 60 seconds | 4.59 ms | 4.73 ms (+3 %) | 0.51 ms | 1.18 ms |
| long river, 163 nodes, 2 hours | 117.8 ms | 131.3 ms (+11 %) | 67 ms | 116 ms |

* Weak:
  1. One large island got slower: the long river by 11 %. The cause was not looked for.
  2. Placing a thing alone costs about twice as much, for it is bound twice.
  3. Which of two senders that are placed at one ms is heard first, if both arrive in one ms, hangs on the order of placing
     (entry 77, "What is told at one instant counts once", point 5).
  4. The limit in `a_step_costs_the_same_beside_a_hundred_and_ten_thousand_idle_nodes` is a factor of 10; measured is 1.0.
  5. `prints.json` holds no case with an input by hand. `check_kept` runs in the tests only.

### From part 2: a guard looks at every step before it is taken

* DONE. The contract is DECISIONS.md 78. The rest of part 2 (the look back, the way of a store as a cubic) is not in it.
* No bit moved: `run_prints`, `run_cases` and `run_same_bits` pass, and no recorded file was changed. In all recorded cases the guard found no fault.
* Tests: we-laws and we-cli together 1023 passed, 0 failed, 0 ignored. Clippy (both, all targets): no warning.
* Speed, example `speed`, before (8771f1e) and now in turn, 8 starts each, shortest times. Steps and calls are the same:

| Thing | Run before | now |
|---|---|---|
| dam, 24 hours | 158.5 ms | 149.7 ms (-5.6 %) |
| stone, 60 seconds | 5.03 ms | 5.09 ms (+1.3 %) |
| long river, 163 nodes, 2 hours | 133.5 ms | 133.1 ms (-0.3 %) |

  Four such series of the program before gave 156.9 to 159.7 ms, 5.01 to 5.04 ms and 132.9 to 134.0 ms. Why the dam is faster now was not looked for.
* Weak: a condition that changes inside a step and is back at its end is seen by the search alone.
