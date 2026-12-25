# Upstream requests from we-mind

1. **we-contracts `TieScale` has no Close and Trust.** `Effect::Tie { scale: TieScale, .. }` can only carry the four
   sparse scales, so an action family cannot express a close/trust change as an effect. Request: add `Close` and
   `Trust` to `TieScale` (and `TieRow::scale`). Worked around: we-mind has its own `person::ties::TieAxis`
   (all six axes, `From<TieScale>`); the talk rule and deed appraisal call `TieBook` directly.
2. **`Effect::Need` delta units are not defined.** we-mind emits (`person::verbs::outcome_effects`)
   Hunger = kcal eaten, Thirst = ml drunk, Sleep = minutes slept, Fatigue = met-minutes. we-body / we-sim should
   adopt or document these units in we-contracts.
3. **we-body `NeedsView` has no "minutes since food / drink".** The s07 urgency curves use minutes since the last
   meal and drink. Worked around: `AgentView::with_body` maps `hunger_pm` / `thirst_pm` to the equivalent minutes
   (1000 permille = the need limit). Native `last_food_m` / `last_drink_m` read-outs would be exact.
4. **One calendar (s07 7.1).** we-mind's `person::work::WeekCalendar` (7-day week, keyed offset) is used by both the
   choice and the shift law. If we-sky's calendar defines `week_len` and a weekday, we-sim should build the
   `WeekCalendar` from it (or we-sky should expose `weekday(LocalDay)` with a 7-bit-compatible week) so there is
   still exactly one source.
5. **`Party` has no Org.** Employers are `Party::Place(workplace)` or `Party::Group`; treasuries `Party::Polity`
   (allowed to go negative in `Accounts`). Fine as is; noting the mapping.
6. **Gear (s07 3.8)** is assigned to we-sim/we-space by ARCHITECTURE.md section 3 (`gear` in we-sim, item registry in
   we-space) and is not implemented in we-mind.
7. **Occupation data.** `we_mind::OccupationTable` loads a JSON array of `OccupationData` rows (serde_json, already
   a dependency). `Default` is the built-in const table. If the workspace adopts RON for data files, the same serde
   structs can be read from `data/occupations.ron` with no other change.

## Integration round 1 status (2026-12-20)

- OPEN: nothing in this file was implemented upstream in this round; every local workaround named above is still in place and still needed.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `TieScale::Close` and `Trust`; `From<TieScale>` maps them; `TieAxis::scale()` gives the way back.
- OPEN: items 2-7.

## Integration round 3 status (2026-12-20)

- RESOLVED: item 2 - the units of `Effect::Need.delta` are documented on the variant in we-contracts (Hunger kcal, Thirst ml, Sleep minutes, Fatigue MET x 10 x minutes).
- OPEN: items 3-7.

## Integration v2 fixer (spec-mind-perc F1, F6)

8. **we-contracts `MoodAxis` has no Stress (spec-mind-perc:F1).** w1 3.11 (lines 737-741) sends a mood effect keyed
   `stress` to `mood.stress_add`; s07 3.3 weights the memory by (dp, da, ds). The contract axis is only
   Pleasure/Arousal, so we-acts-social maps its Stress to None and no action can move stress. Request: add
   `Stress => "stress"` to `MoodAxis` (we-contracts/src/scales.rs:40) and map it in we-acts-social contract.rs:76.
   Then we-mind effects.rs sums a third component per person and passes it as `dstress` to `MindState::feel`
   (today hard-wired 0). Not done here: the variant does not exist, and we-mind cannot add it.
9. **Skill decay call in the active day (spec-mind-perc:F6).** `SkillConfig::default().decay` is now `false`
   (s07 8.10 "off by default"), and `background_day` runs `MindState::decay_skills` after growth. Persons on the
   active path never reach `background_day`; request for we-sim daily.rs: once per person and local day, call
   `p.mind.decay_skills(&derived_sheet(seed, pid, occ, years)?, now, &or.mind)` (a no-op while the switch is off;
   the pass is lazy, so it catches up the unused span since the last pass or use).
10. OPEN - we-mind (found by reading in chunk r1-far-skip-rollup, not run): **`TieBook::decay` stops the decay when it is
    called often.** It stores the value rounded to an integer and moves its anchor to now. `DailySystem::TiesDecay` calls
    it on the whole book once per site and local day, so with two sites at most about 16 h apart a grudge (half-life 30
    days) sticks at about 32: the loss since the last call is under half a point and is rounded away. More sites make it
    worse. Proposed: leave value and anchor alone (`scale_at` reads them lazily) and only remove a sparse scale whose
    value at now is 0 with base 0. That departs from s07 ("rewrite every decaying scale to its value at now"), so it
    needs a DECISIONS.md entry, and `sparse_scales` expects the moved anchor (10, 7 * 1440). Test wanted: calls every
    few hours for 30 days give the same `value` as no call. Goldens with fear, respect or grudge may move.
