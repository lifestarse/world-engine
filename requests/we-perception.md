# Requests from we-perception (wave 2)

1. **we-contracts: `FactValue::Blurred`** (or `FactValue::Unclear`). A ledger value can decay into
   "something, I no longer recall what" (s08 3.3 distortion of strings). DONE: `FactValue::Blurred`
   exists in we-contracts control.rs, and `knowledge::port::fact_value` maps `Value::Blurred` to it.
2. **we-contracts: `PerceptFlag::Stale`**. Attention carry-over (s08 3.14, fix B12) marks percepts
   of sources that are no longer present. we-perception keeps this in `senses::attention::Noticed.stale`
   because the flag scale has no such value. With the flag, renderers could read it straight off the Percept.
3. **we-contracts: optional `PerceptionEnv.visibility_m`** (meteorological visibility from fog or
   haze, s08 8.7). Visibility is derived only from `rain_mm_h`/`snow_mm_h` now, so fog can't be
   expressed. Until then `SenseCtx::with_visibility(Some(v))` (and `light::Haze` grades) carries it
   locally; the engine could fill it from the field once the env has it.
4. **we-contracts: `ports::Knowledge::top` ordering note**. we-perception returns rows in the ledger's `ranked` order
   (recall strength and importance, ties broken by fact id). Please document the expected order in
   the trait so other implementers match it.
5. **we-contracts: `SensesPartFunctions::best_eye`** returns `left.or(right)` when only one eye is
   reported, so a body view with only `left_eye = Some(0.0)` reads as blind. s08 3.9 wants each
   missing eye to default to 1 before the max. we-perception now computes this locally in
   `senses_of`; please align `best_eye` (`max(l.unwrap_or(1), r.unwrap_or(1))` when either is given).

## Integration round 1 status (2026-12-20)

- OPEN: nothing in this file was implemented upstream in this round; every local workaround named above is still in place and still needed.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `FactValue::Blurred`; the knowledge port and we-world observe map `Value::Blurred` to it.
- RESOLVED: item 2 - `PerceptFlag::Stale`; attention marks stale percepts and ranks them last.
- RESOLVED: item 3 - `PerceptionEnv.visibility_m: Option<f64>` (validated positive); `SenseCtx::new` seeds the fog visibility from it.
- RESOLVED: item 4 - ordering doc on `Knowledge::top`.
- RESOLVED: item 5 - `best_eye` treats a missing eye as acuity 1; the observer reads `best_eye().unwrap_or(1.0)`.

## Integration round 3 status (2026-12-20)

- Nothing left open: items 1-5 were RESOLVED in round 2; nothing new this round.

## Integration round 5 (fixer, 2026-12-20)

- NEW API for we-sim request 7: `we_perception::senses::plain::{perceive, perceive_in, Segment, Walls}`. You pass an observer, sources and wall segments in plain metres, plus the ambient lux (None means 0 lx; lamps among the sources still give light). It calls `perceive_one` through a segment geometry. Sight and smell are blocked by any crossed segment, and the sound losses of all crossed segments add up. Tests are in `senses/plain.rs`. The patch side is still OPEN in we-sim: `PatchRun::sense` has to be replaced by this call.
- s08 8.2 bridge: `learn_percepts` now also skips percepts carrying `PerceptFlag::Stale`, not only `Noticed.stale`. New `bridge::learn_noticed(&[Percept])` and `bridge::SceneNoticed` gather the best non-stale percept per (observer, source, channel) over a scene and run one bridge pass with `learn_into`. The wiring is still OPEN in we-links. `PerceptionLink::perceive` should call `SceneNoticed::note` after `attend`, and a scene-end hook with `LinkWorld` should call `learn_into(&mut w.state.knowledge, ..)`.

## Integration v3 round 1 status (branch fix/r1-effects-contract)

- NEW (REQ-TRACEKEY, DECISIONS.md 25): `we_perception::senses::traces::perceive_traces(&Senses, lux, &[TraceAt]) -> Vec<TraceView>`
  (also exported from `senses`) decides which traces a person perceives at the place he is in. A sight trace needs known
  light and `SightLevel::Figure` or better, with its freshness as contrast; a smell trace needs a smell above threshold and
  no light; a touch trace (the "draft" of an aired room) is felt by whoever is awake with a sense of touch, in any light. The
  freshness bands are those of s13 5.3.5 (0.25 and 0.75), shared with we-acts-social through `we_contracts::scales`. The result has the exact `TraceKey`, the channel and a freshness band, one entry per channel and key (the freshest).
  The size, distance and smell strength constants are [NEW] [unverified]. Tests are in `senses/traces.rs`.
- WIRED: we-world `observe.rs` (`traces_seen`) passes the rows of the acts trace store with the person's own senses and puts the
  result in `WhereView.traces`; a person who is asleep, unconscious, dead or without a body gets none. Tests in `observe::trace_tests`:
  `a_trace_left_at_the_place_is_perceived_by_its_exact_key` (a sleeper, no body) and
  `the_unconscious_and_the_dead_perceive_no_trace` (an unconscious and a dead body; an unconscious, sleeping and dead actor of a
  running scene). `person_senses` does not tell `senses_of` about consciousness, so for the unconscious the `awake` gate of
  `traces_seen` is the only guard. Nothing is open here.

## Integration v3, coordinator round 1 status (2026-12-24, chunk r1-names)

- OPEN: s05 8.12, the glance estimate of counted things. `we_checks::approx` (`approx_band`, `round_sig`) is
  reachable over the `checks` edge, but no perception code calls it, and `Source` / `Percept` in we-contracts
  carry no count, so no agent gets an approximate quantity. Needed: an optional count on `Source` (filled by
  we-world) and an optional glance estimate on `Percept` with a type owned by we-contracts (it cannot name the
  we-checks type, both are layer 1). Details and the done-when test: the OPEN item for s05 8.12 in
  requests/we-names.md.
