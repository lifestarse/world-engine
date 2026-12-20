# Integration v2 audit

Confirmed findings, grouped by crate, severity first. Evidence is raw command output or file:line, as checked by the audit agents. The earlier integration's own claims are not trusted.

## Critical

### we-body / we-sim: body mass grows without limit (T1, merged WB-01)
- File: crates/we-sim/src/daily.rs:158 (ration), :265 (call); needs.rs:454; action.rs:761.
- Adults reach 100-124 kg of fat after a simulated year and the toddler goes from 8.8 to 26-29 kg, on every seed, live and long-skip. phys.mass_kg stays at the birth value.
- Cause 1: the ration is per local day (daily.rs:265) but needs.rs step_once burns BMR/EARTH_DAY_MIN per minute. At day_min 1130 the body is fed about 1.8x what it burns.
- Cause 2: the ration assumes PAL 1.4, but mean_met is None when no met_min is reported, so the body burns 1.0 BMR. That gives about +34 kg/year even at day_min 1440. credit() (needs.rs:394-403) sends all surplus to fat. action.rs:761 hard-codes effort_kcal: 0.
- Cause 3: body.rs:1082 mover_view uses profile.kg, which is never updated from needs.reserves.kg.
- Reproduction: one standard year, male age 30: 72.2 -> 144.8 kg at day_min 1130, 105.9 kg at 1440, 86.9 kg at 1706. Age 2: 12.3 -> 40.5 kg at 1130.
- Fix: use standard days at daily.rs:265. Make the ration match the applied MET. Fill effort_kcal. Sync profile.kg with reserves.kg. Add year-long regression tests at day_min 1130, 1440 and 1706 (adult within 2 kg, toddler under 3 kg/year).

### we-world / we-sim / we-hazards: performance target missed (T6, merged REQ-WORLD-10, WB-09)
- DECISIONS.md:10 targets about 2000 people for 1 year in under 60 s on one core.
- Measured on release: 2000 persons, long skip, 30 days: killed at 417.8 s user (timeout 420), no result. Live, 1 day: 135.95 s, 1.01 GB. 200 persons long skip, 60 days: 25.3 s (about 154 s/year). 9 persons live, 30 days: 11.1 s (about 135 s/year). 9 persons long skip, 1 year: 20.2 s (under target).
- Cost is superlinear. requests/we-world.md:126 says "partly done", which is wrong. Mark item 10 as unmet.
- Fix: profile the long-skip path. Cache cataclysm chains. Keep minute LOD only for observed agents. Open inspect and serve from snapshots. Add a 60 s release benchmark.
- The debug-suite timing and the replay-on-start claims were not re-timed.

## Major

### we-body: thirst and water balance (T2, merged WB-08)
- File: crates/we-body/src/needs.rs:137, 283, 417-468, 567; body.rs:715; we-world observe.rs:127.
- Water norm depends only on sex (needs.rs:137), so a 12 kg toddler starts at 4.18% dehydration.
- A long Reserves::step throws water away (deficit floored at 0 per chunk, needs.rs:468). Drinking exactly the norm in one 1440-min step leaves a 2274 ml deficit. The same drinking in 144 ten-minute steps leaves 625 ml. This contradicts the needs.rs:3 header.
- Pain uses water_level while observe uses felt_water_level (gut subtracted), so observe says thirst "none" while pain is 10-15.
- The dehyd2 flag never clearing is by design. Child food portions live in we-mind verbs.rs:150-164, not in we-body.
- Fix: scale the water norm by mass and age. Spread gut intake across a long step. Align pain with the felt level. Add the listed tests.

### we-world / we-society / we-acts / we-sim: static society (T3, merged REQ-WORLD-3)
- File: crates/we-world/src/genesis.rs:252-267 (MapPolity::facts hard-coded army 0, guard 0, law None), :612-625; we-society/src/household.rs:233; we-sim/src/law.rs:294-300.
- Polity facts are stubbed, so stance is never Enemy and the guard step never runs. No gap is reported.
- 8 of 9 people have no occupation because home.people never sets init.occupation.
- Births are structurally impossible for seed 42: household.rs:233 picks 'husband'/'partner' without the head's sex, and the only fertile woman is an acquaintance.
- Zero deaths in a year among people aged 63 or younger is statistically normal. There is no daily marriage system, which is v1 scope.
- Fix: genesis polity from a society world, or emit a gap. Give working-age adults an occupation. Choose the partner relation from the head's sex. Record marriage as out of scope.

### we-cli / we-world / we-sim: deleted sky tests (T4, merged TW-07)
- File: crates/we-cli/tests/e2e.rs:796; crates/we-world/src/god.rs:67.
- we-cli sky.rs was deleted along with 3 tests. The deletion itself was legitimate (requests/we-cli.md item 1). Coverage was lost: exact lux values (400, 0.001, 105000, 26250), the light-state boundaries, and any direct test of GodView::sky_at.
- e2e.rs:796-799 only checks shapes.
- Fix: restore the lux checks in we-sim sky.rs tests. Add a we-world god.rs test (bit-for-bit vs we_sky::sky::sun_at, ranges, None for bad input, bare lux).
- Not verified: whether higher test counts in other crates hide merged or deleted tests.

### we-sky: bay_response and tide properties untested (TW-01, merged DEC18, F2, F3)
- File: crates/we-sky/src/tides.rs:270.
- No test calls bay_response. DECISIONS 18 requires 2.4396 (rel 1e-4) at g = 9.81.
- The probe gives 2.439375, so the code meets the spec. Only the regression guard is missing.
- Not ported: p3 §3.9 bay checks, swing_bound over random systems, 400 random moons with a Fundy bay, flat-moon monotonicity, the shallowest-depth cap.
- Note: use the spec bay {300, 90->8 km, 110->22 m}. The 250/80/5/100/10 bay gives 1.99.

### we-sky: rain-moistening rule changed without a record (TW-02, merged F1)
- File: crates/we-sky/src/weather/physics.rs:68, :238; engine.rs:996-1004; spec/p4-weather.md:436.
- Spec: target 0.92*es. Code: cap at es(wet bulb of the pre-rain air), at every temperature. There is no DECISIONS entry.
- The exact assert (1e-9) was widened to a 0.88-0.92 band (transcript Edit 16:36:31Z).
- Rain-hour RH drops from 92% to about 68-70%. Even 12 C / RH 80 gives 0.8667 against the spec's 0.92.
- The root cause (day-base vapour, engine.rs:806-808) is untouched, and the we-world genesis.rs:136 'livable' workaround remains.
- Fix: restore the spec rule and the exact assert, or record a DECISIONS entry and make the cap physical. Replace the band with exact asserts.

### we-world: golden re-blessing without an audit trail (TW-03, merged G7)
- File: crates/we-world/tests/stage_env.rs:208-216; genesis_full.rs:72-80.
- Any value of WE_BLESS blesses, including 0. The test writes the golden and then compares against what it just wrote. No old-to-new diff or reason is recorded, and no BLESS_LOG exists.
- Blessed in every round (r1 to r4). The current goldens match the code, but nothing explains why they moved. The repo has a single commit, 149a8d6, so ARCHITECTURE.md:1844 cannot be enforced.
- Fix: one helper requiring WE_BLESS=1 plus WE_BLESS_REASON, printing diffs and appending to BLESS_LOG.md. Re-bless once with a reviewed reason.

### we-astro: N-body never runs by default (TW-04)
- File: crates/we-astro/src/orbits/mod.rs:16; Cargo.toml:13; nbody.rs:862.
- The 9 nbody tests sit behind the 'nbody' feature, which nothing enables. This is a coverage gap, not a test the integrator weakened. It was set up by the crate builder.
- Run: 8 passed, 1 ignored in 1.50 s. verify_planets_full_spec passes in 77.72 s.
- Fix: add --features nbody to the standard test command, and give the full-spec test a schedule.

## Minor

### we-world: seed picked by trial (TW-06)
- File: crates/we-world/tests/determinism.rs:108-109, :142-144.
- LIFE_SEED was changed from 7 to 5 after a probe of seeds 1..=10, so the born >= 1 and died >= 1 asserts hold. Seed 7 gave born 0.
- Fix: aggregate over several seeds and assert rate bands.

### workspace: ignored tests (T5, merged TW-10 to TW-13)
- polity.rs:2152 probe has no asserts. we-planet tests.rs:1241 sweep, we-sky p4_batch_names.rs:113 perf, we-cosmos chain.rs:156 subdivision 5, and we-astro nbody.rs:862 are ignored, some without a reason.
- All pass in release with --ignored. Nothing is hidden, but they run in no CI job.
- Fix: delete or assert the probe. Un-ignore the 2.4 s sweep. Add reasons. Add a release script for the ignored set.

### workspace: warning suppression (G1, merged S19)
- Shims exist at we-world engine.rs:846-851, scene.rs:2590, we-links process.rs:203, water.rs:371, hazards.rs:401-403, we-hazards cataclysm/world.rs:857, local/day.rs:323/367/404, and we-sim action.rs:685. They only keep unused imports alive.
- The real count of allow attributes is 176, not 190. 79 are too_many_arguments and 8 are dead_code.
- melt_day is redundant, not a bug. day_min in Travel is not a bug.
- Build, test and clippy are clean, and the seed 42 fingerprint fe0109593fc0fcc6500bccda4a85ae6c reproduces.
- Fix: delete the shims and their imports, then use #[expect].

### we-acts-material: onet-embedded never enabled (TW-05, merged REQ-ACTS-MAT-6-7)
- File: crates/we-acts-material/src/trades.rs:1310.
- embedded_pack_equals_the_data_files only runs with --features onet-embedded, and passes there (22 trades tests).
- The claim that a deployed world depends on TradesPack::bundled_dir is false. Nothing outside the crate uses it, and v1 loads no data packs (DECISIONS 12).
- Do not enable the feature from we-world (ARCHITECTURE 10.1 forbids embedding). Run it as a second test pass, or delete it.
