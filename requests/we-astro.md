# Requests from we-astro

1. **we-core::math: add `asinh`** (libm has it). we-astro has a local `util::asinh` built from
   `ln`/`sqrt`; one shared wrapper would keep every crate on the same libm path.
2. **we-core::math: add `floor`/`ceil`/`trunc` re-exports** (optional). we-astro uses `f64::floor` and
   `f64::ceil` directly; they are exact IEEE operations, so this only matters if clippy.toml ever
   disallows them.
3. **Root Cargo.toml**: `cargo` warns "unused workspace dependency `libm`" for every crate build.
   we-astro does not depend on libm directly (it goes through we_core::math), so the warning is not
   ours to fix. Either drop `libm` from `[workspace.dependencies]` or have we-core take it as
   `libm.workspace = true`.
4. **we-world (consumer note)**: the orbits subsystem keeps time as f64 Julian years from the system
   epoch (`Star::epoch_cosmic_yr`, cosmic years). we-world needs a single conversion
   `Instant -> years since epoch` when it calls `StarSystem` queries, and should register
   `we_astro::KIND_AUDIENCES` and `we_astro::DOMAINS` in its global checks.
5. **we-world (consumer note, pass 2)**: `StarSystem` now has stable `BodyId` handles
   (`body_id`, `body`, `body_name`, `parent_id`, `moons_of`) and typed queries (`position_of`,
   `mass_of`, `radius_of`, `period_of`, `distance_between` with `Au`/`Yr`/`Kg`/`Km`). Ids survive
   collisions and do not depend on the order events were applied, so they can be stored in world
   state instead of names. There is a new RNG domain, `astro.orbits.body_id`, which is already listed in `we_astro::DOMAINS`.
6. **we-world / we-sky (consumer note, pass 2)**: small bodies now precess secularly (p2 7.12).
   `SmallBody` carries an optional `secular` field. Use `small_body_elements(sys, b, t)` for elements at t.
   `perihelion_au()`/`aphelion_au()` give the values at the epoch, and `perihelion_min_au()`/`aphelion_max_au()` give the bounds over all time.
7. **we-world (consumer note, pass 3)**: `StarSystem::to_json` now writes a compact save. The derived
   secular model and the segments are left out, and `from_json` rebuilds them bit for bit from the
   planets, the events and the stored frequency override. `to_json_full` still writes the full
   model, and `from_json` reads both forms as well as older saves. `scan_hazards_parallel(sys, q, threads)`
   uses `std::thread::scope` (rayon is not needed) and returns exactly what `scan_hazards` returns.
   `StarParams::stage_blend_frac` (opt-in, default None) smooths L and Teff across stage boundaries.
   Small-body secular theory is now re-derived for each secular segment (`SmallSecular::pieces`).

## Integration round 1 status (2026-12-20)

- RESOLVED: item 3 - the "unused workspace dependency libm" warning is gone (we-core uses the workspace entry).
- OPEN: items 1-2 (`math::asinh`, `floor`/`ceil`/`trunc` re-exports) - not added; the local `util::asinh` stays. Items 4-7 are consumer notes; we-world was not changed for them.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `we_core::math::asinh` (plus acosh, atanh) exists, clippy.toml forbids the f64 methods; we-astro `util::asinh` is now a re-export of the core one.
- RESOLVED: item 2 - `we_core::math::{floor, ceil, trunc, round}` exist.
- NOTE: items 4-7 are consumer notes; nothing to do upstream.

## Integration round 3 status (2026-12-20)

- RESOLVED (we-cosmos 7): `orbits::{key_to_hex, default_belts, secular_inputs}` are public and re-exported from `orbits`.

## Integration v2

- tests:TW-04 (reclassified: test-coverage gap, not weakened). The N-body module and its 9 tests are behind the optional `nbody` feature (spec p2-orbits.md 591/739), so at the time of this entry `cargo test --workspace` never ran them (no longer true, see the end of this item). Request for the orchestrator (ARCHITECTURE.md ~lines 1825 and 1862 and any CI script, outside the we-astro lane): add `cargo test -p we-astro --features nbody` (about 1.5 s) to the standard test command, or use `cargo test --workspace --all-features`; run `cargo test -p we-astro --features nbody -- --ignored` (about 78 s) in the pre-release/nightly pass. Only the doc comment of verify_planets_full_spec was changed in we-astro. SUPERSEDED by the fixer-pass entry below: the self dev-dependency makes `cargo test --workspace` run the N-body tests that are not #[ignore]d (now 17 of 18). `scripts/check.sh` adds a run with the feature named (`nbody` stage) and the #[ignore]d test (`ignored` stage, which names the feature as well); both passed on 99de8ab (2026-12-25), in 33 s and 519 s, compilation included.

## Integration v2, fixer pass

- tests:TW-04 FIXED in-crate: `crates/we-astro/Cargo.toml` now has a self dev-dependency `we-astro = { path = ".", features = ["nbody"] }`, so every test build of we-astro (`cargo test -p we-astro` and `cargo test --workspace`) compiles the N-body tests (now 18) and runs all but `verify_planets_full_spec`, which stays #[ignore]d. Normal builds of we-astro and its dependents still have `nbody` off. Still recommended for the orchestrator: a pre-release run of `cargo test -p we-astro --release -- --ignored` (about 78 s). COVERED since by `scripts/check.sh`: the `ignored` stage includes it (in release, workspace-wide), and the `nbody` stage runs the other N-body tests. Both name the feature (`--features we-astro/nbody` in the workspace-wide `ignored` stage), so neither depends on the self dev-dependency; `the_check_run_covers_every_suite_under_ci` (we-world `tests/check_script.rs`) pins both commands. Both stages passed on 99de8ab (2026-12-25), in 33 s and 519 s, compilation included.
- Dormand-Prince silent failure FIXED: `dormand_prince` returns `AstroResult` (Err on the step limit, a step underflow, or an invalid tolerance or time), a non-finite trial step is rejected and retried with a smaller one, and `integrate_nbody` validates `NBodyOpts.tolerance`. Before, it returned the unfinished state as if it had reached the end time. 3 new tests in `orbits/nbody.rs`; they pass (99de8ab).
- N-body input and state checks FIXED: `integrate_nbody` rejects an a_scale key that is not a planet (UnknownBody) and a value that is not finite and > 0; a non-finite state or energy is an error in both integrators (coverage below); the default step no longer skips a planet without an elliptic orbit; the Wisdom-Holman map rejects a dt_yr below the f64 resolution of the run's times (it used to loop forever), and the default step must be > 0 too (it could underflow to 0 and loop forever when every time is 0); `moon_stability`, `moon_stability_with` and `verify_moons` need orbits > 0, also for a planet without moons; `mean_longitude_drift`, `planet_stability`, `verify_planets` and `compare_secular` need span_yr finite and > 0; `NBodyEphemeris::build` needs finite t0 <= t1 and at most 1,000,000 steps, and drops equal frame times, and its last frame is exactly t1 (rounding could end it an ulp early, so that the state at t1 was an error; test `ephemeris_checks_its_span`); `NBodyEphemeris::state` rejects a non-finite time. `StarSystem::with_mean_motion_calibration` rejects a scale that is not finite and > 0 as well (test `mean_motion_calibration_feeds_the_model`). 6 new tests in `orbits/nbody.rs`; they pass (99de8ab). Coverage of the state check, all in `non_finite_states_are_errors`: the check of the initial state, shared by both integrators, by runs of both integrators with Earth at 1e-200 AU, at times 0.0 and 0.01 (infinite initial energy); the output check of Wisdom-Holman by a run with Earth at 1e200 AU. The output check of Dormand-Prince has no test of its own: `dormand_prince` already returns an error instead of a non-finite state (`dormand_prince_reaches_the_end_time_or_fails`), and reading the code gave no input that passes the initial check and ends with finite coordinates but a non-finite energy.
- spec-physics:F4 FIXED: `milky_way_today` and `rates_today` now also check the p1 3.4.7 census and 3.5.2 rate reference values to within 1%. The old band checks are kept.
