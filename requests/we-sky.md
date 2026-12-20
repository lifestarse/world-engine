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
