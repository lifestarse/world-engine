# Requests from we-sky

1. Root Cargo.toml: the workspace dependency `libm` is unused, and cargo warns about it on every build.
   we-sky uses we_core::math. Remove it if no other crate needs it.
2. Nothing else is needed upstream. we-sky depends only on we-core: rng, id, time (Epoch, Instant, Span, DayClock), canon, math, store::Lru and geo.
3. Spec question (p3 6, not an API change): the Fundy-shaped bay gain 2.4396 is only reproduced with
   g = 9.81 m/s^2; the system's own surface gravity (9.8199) with its M2 frequency gives 2.4362. Please pin
   which g and omega the spec number assumes before it is asserted. No test asserts it yet.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 1 - the unused workspace `libm` warning is gone.
- OPEN (new integration finding, not from this file): the weather engine raises humidity to 92 % of saturation near rain at any air temperature (`weather/engine.rs` build_hours) and keeps the air temperature, so hot wet sites reach wet-bulb temperatures above 35 C for days (seed 42, lat 36.8: daily mean 38 C at 84-96 % RH). The body model rightly kills everybody there. Worked around in we-world genesis (the home must pass `we_sim::daily::livable`); the engine itself is unchanged.

## Integration round 2 status (2026-12-20)

- RESOLVED (finding from the integration demo): rain moistened hot dry air towards 92% RH at the air temperature, which could make humid heat that killed the home population. `build_hours` now caps the target vapour at the saturation of the wet bulb (`physics::rain_vapor_target_hpa`, test `rain_moistens_hot_air_only_to_the_drops_saturation`); the temperature is not changed, so the day-mean and continuity invariants hold.
- OPEN: item 3 (Fundy bay gain) and the g question stay for DECISIONS.

## Integration round 3 status (2026-12-20)

- NOTE: item 1 - `libm` is used by we-core, so the workspace dependency stays (no warning).
- OPEN: item 3 (Fundy bay gain, g) stays a DECISIONS question.

## Owner decision (2026-12-20)
- RESOLVED by DECISIONS.md item 18.

## Integration v2 status (2026-12-20)

- REVERTED (supersedes the round 2 RESOLVED item): the wet-bulb cap on rain moistening (`physics::rain_vapor_target_hpa`) was never in the spec or DECISIONS.md. `build_hours` again follows p4 3.12 exactly (`If wet map and 0.92·es > e: e += moist·(0.92·es − e)`), and `tests/p4_spec_checks.rs::rain_hours_are_moistened_to_92_percent_at_their_own_temperature` checks it. The cap had pushed rain-hour RH down to about 68-70 % on every wet planet, and it did not remove the hot-humid problem either.
- OPEN (round 1 item, still unresolved): hot wet sites can have wet-bulb temperatures above 35 C for days. The cause is upstream of rain moistening, in the day-base vapour (p4 3.10, `weather/engine.rs` day base, rh_day up to 0.97·es(tbar)) and the climate it is fed. A physical fix needs an owner decision (a DECISIONS entry plus updated p4 spec text), for example an isenthalpic step that cools T toward Tw, or a change to the day-base vapour or the climate input. Until then the we-world genesis `livable` filter (`crates/we-world/src/genesis.rs:279`) stays a documented workaround.
- NOTE: the p4 6 performance targets (`tests/p4_batch_names.rs::performance_targets`) are `#[ignore]`d because they measure wall-clock time. They only run with `cargo test --release -p we-sky --test p4_batch_names -- --ignored`. The `ignored` stage of `scripts/check.sh` includes them (in release, with every other `#[ignore]` test); the stage passed on 99de8ab (2026-12-25) in 519 s, compilation included.
