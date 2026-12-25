# Requests from we-world (wave 6)

Upstream changes we-world needs or works around. Nothing outside `crates/we-world` was edited.

## Defects found

1. **we-space / we-sim: `WhereaboutsRegistry` breaks `WorldState::snapshot()`.**
   `WhereaboutsRegistry.people` is a `BTreeMap<ActorId, Whereabout>`; `ActorId` is a newtype-variant enum,
   which canonical JSON refuses as a map key ("map key must be a string, integer, bool, unit variant, id or a
   KEY_MARKER type"). As soon as one actor is placed, `WorldState::snapshot()` and `fingerprint()` return an
   error. Repro: `WorldState::new`, `st.whereabouts.place(ActorId::Person(PersonId(5)), PlaceId(9), None, None)`,
   `st.snapshot()`.
   Workaround in we-world (`engine::pack_state` / `unpack_whereabouts`): the snapshot holds the state with an
   empty registry plus the registry rows as `Vec<Whereabout>`, put back through `place` / `start_move`. The
   registry's movement event list is not saved (nothing reads it outside we-space tests), and a transit's
   `TransportMode` is recovered from its `TravelMode` (Bicycle and any other mount both come back as Bicycle).
   Wanted: serialize the map as pairs or a `store::Table`, and a public row iterator / constructor from rows.

2. **we-sim: events carry no instant.** `events::to_event(ev, at, ..)` takes the instant from the caller, and
   `daily::advance` returns one flat list, so every event of one call is stamped with the end of the call
   (one standard hour at most in the normal loop, the whole span in a long skip). Wanted: an instant on
   `SimEvent` or a sink called as events happen.

## API gaps (worked around locally, marked `[NEW]` in the code)

3. **we-society: no public polity facts for genesis worlds.** `try_polity_world` rejects genesis biospheres, so
   we-world's `genesis::MapPolity` builds the `PolityOracle` from `try_genesis_map` by year and can report
   only the population. Army, wars, allies, conscription, guard and law stay empty, so `polity::stance` is never
   `Enemy` in a generated world and the automatic fight-scene trigger cannot fire from a war. Wanted: a
   `PolityOracle` (or `PolityFacts` by year) for genesis worlds.

4. **we-links / we-body: no builder of a `SceneActor` from a `Person`.** we-world applies the body profile,
   posture, sleep, pain and the hunger / thirst snapshot. Wounds, gear and held items, languages, ties and
   literacy are not loaded, and the scene body state is not folded back into `we_body::Body` on close (only
   `Scene.effects` are applied). Wanted: `population::actor_of(st, data, or, pid, at) -> SceneActor` and a
   fold-back function.

5. **we-sim / we-space: who owns the place graph of a site (see requests/we-sim.md 27, 28).** we-world derives a
   minimal graph per site in `places::site_graph` (street, market, optional water, one dwelling per address, one
   workplace per occupation) and fills `WorldOracles.roads` with `GraphRoads`. `we_space::graph::build_places`
   was not usable: it wants its own household / address types, not `we_sim::homes::Address`. Wanted: an adapter
   or the graph stored in `WorldState`.

6. **we-links / we-fight: no public list of fight options of an actor in a `Scene`.** Building `we_fight::Cx`
   needs the private ports of we-links, so the fight rows of a controller's menu are a fixed key list
   (strike or approach the nearest enemy, withdraw, flee, surrender, stand). Wanted:
   `we_links::fight::options_of(&Scene, ActorId) -> Vec<MoveOption>`.

7. **we-acts: no `Facts` builder from the world or a scene.** The dispatcher starts from `Facts::human()`,
   adjusts pain and sleep from the body and adds the entities the frame names. Wanted: `Facts` from
   `(WorldState, PersonId)` and from `(Scene, ActorId)`.

8. **we-cosmos -> we-hazards adapter.** `PlanetModel::cataclysm_planet` and
   `we_hazards::cataclysm::PlanetInput` are different types; we-world converts through a serde re-read
   (`genesis::oracles`) and records a gap if it fails. Wanted: a typed `From`.

9. **Workspace constants are not uniform.** `DOMAINS` is `[Domain; 3]` in we-environ and `&[&str]` in
   we-acts-social; we-body, we-fight and we-planet export none at the crate root, so the domain-uniqueness test
   in `crates/we-world/tests/workspace.rs` cannot cover them. `KIND_AUDIENCES` is missing in we-links, we-body,
   we-fight, we-society, we-hazards, we-environ, we-sky and we-planet. Wanted: `pub const DOMAINS: &[Domain]`
   and `pub const KIND_AUDIENCES` at every crate root.

## Observations

10. **Speed of the world layer.** In a debug build a standard day of a 10-person Active site costs about 1-2 s
    (`tests/engine.rs` takes about 34 s for roughly 20 simulated days in total). Not measured in release.

## Changes inside we-world's own manifest

- `we-astro` added to `[dev-dependencies]` of `crates/we-world/Cargo.toml` (an existing workspace dependency),
  for the domain and event-kind uniqueness tests.


## Pass 2 additions

- we-links: SceneEvent of a fight row keeps only code, actor and target. The fight's own per-event data (the forced flag, weapon, body part) is lost, so we-world's w3 3.12.1 move-failure attribution can only spot forced rows by the code "forced" and the forced phase. Wanted: SceneEventKind::Fight { code, forced: bool, weapon: Option<WeaponKey>, part: Option<BodyPart> } (serde-default fields).
- we-links: registry.perceive mutates the scene (wake rolls, attention). we-world needs the percepts after resolution (w3 3.12 perceive_rows), so it runs perceive on a clone of the Scene every moment. Wanted: a read-only percepts_of(&Scene) -> Percepts.
- we-body / we-contracts: there is no conversion from we_body::types::Wound to the contract Wound that sits on ActorSheet. we-world converts with a serde round trip (the extra fields land in Wound.extra). Wanted: From<&we_body::types::Wound> for we_contracts::body::Wound, plus a Body -> ActorSheet builder (age, mass, height, sex, wounds, blood loss, conditions).
- we-sky / we-sim: no calendar oracle for the planet (its year length and seasons by latitude) is reachable from WorldOracles. PerceivedTime.season and day_of_year therefore come from the standard year ([unverified] in stage::calendar_view). Wanted: WorldOracles.calendar giving (season, day_of_year, year) at (lat, instant).
- we-fight: the options and the outcome need a Cx, which we-world builds by hand from we_links::fight::ScenePorts::of and FightCtx::new. Wanted: we_links::fight::{options_of(&Scene, ActorId), outcome_of(&Scene)} so that the ports and context stay in one place.

## Pass 3 additions

- we-sim / we-environ: the scene environment (w3 3.6.1) is built inside we-world (`surround::outside_point` / `inside_point`) from the planet's hourly weather and `we_sky::light::sky_view`, because `we_environ::env::env_of` needs a full `EnvCtx` (CellClimate, GroundCell, Indoors) that no oracle hands out. Daylight factors per `Light` class are [NEW] [unverified] constants here. Wanted: a WorldOracles hook `env_at(site, place, at) -> EnvResult<EnvPoint>` built on `env_of`, so hearths, cover, smoke and the real ground of the place are in it.
- we-environ: the water temperature window (w3 3.16 `temp_of`) is integrated in we-world (`surround::temp_window` / `water_temp_of`) with `WaterTempState::step_hour`, one weather hour at a time and cached per scene hour. The spec's optimisation (advance the next hour by one row, bounded LRU caches) belongs next to `WaterTempState`. Wanted: `we_environ::water_temp::temp_of(rows_fn, depth_m, flux, hour)` with that cache.
- we-environ / we-space: the street and district grids of the nearest-water search (w3 3.16) are not exported; we-world uses its own 5 x 5 grids (100 m, 1 km) [unverified]. Wanted: the grid the water place entered the place graph by.
- we-body: a fight faint is laid on with `Vitals::faint` plus a direct `unconscious_s = FAINT_ON_S`, and woken by clearing `loc_cause` (w3 3.15 body_faint). Wanted: `Body::faint_from_fight(at)` / `Body::wake_from_fight()` that keep the body's own event stream.
- we-links: `SceneActor.hands` is still not loaded from the world item registry (w3 3.13), and pending hand transfers (draw/stow ready_s) have no store. Wanted: a scene_start hook that fills hands, carried and worn from `WorldState` items, and a `hand_moves` map on the Scene.


## Pass 4 (we-world)

- we-sim: a sky for bare worlds is still absent by design (`sun_elevation` is None without a planet model). we-world now uses `EngineConfig.bare_lux` (constant overcast daylight, 10 000 lx in `EngineConfig::bare()`) for the scene environment and light. A `WorldOracles` light oracle (lux and sun elevation per site) would let bare worlds have a day and night.
- RESOLVED (code written, not yet built): we-body has `Body::timing_view(load_kg, env, reaction_ms, ctx, params)` and we-world `pending_seconds` uses it on the ground and light of the scene; the hand-built `TimingView` on flat dry ground is gone. See the r1-body-wiring section at the end of this file.
- we-body / we-perception: a `Body -> SensesBodyView` builder. we-world fills age, alcohol, pain, fatigue and sleep for the seating acuity and leaves the rest as gaps.
- we-links: `SceneItem::from_item(&we_contracts::items::Item, holder)` and a scene-end fold-back of scene items into the world item registry. we-world now loads the cast's gear (hands, worn, carried) into `Scene.items` and `SceneActor.hands` at scene start and admit; hand transfers (draw/stow ready_s) are still not modelled.
- we-contracts: `Speech.to` for a visitor behind a closed door. we-world uses a Stranger handle of the visitor in `Observation.pending` (kind Request, what "open_door") so that a controller can address him.

## Pass 5 (we-world, review fixes)

- we-links: `Scene::advance_clock` accumulates `seconds += step_s` (and derives `minute` from it), which drifts for non-integer steps (600 steps of 0.1 s give 60.00000000000058). w3 invariant 1 says `t_s = moment * step_s`, never accumulated. Wanted: `seconds = moment as f64 * step_s` and `minute` from that. we-world no longer reads `Scene.seconds`: the Time end rule uses `moment * spec.step_seconds()`.
- RESOLVED: `WeatherSample.snow_mm_h` exists (the snow part of `precip_mm_h`, filled from the hourly weather; requests/we-sim.md, integration round 2). Every reader splits a sample with `we_sim::sky::rain_and_snow` (a sample without its own split is all snow at or below 0 C and all rain above), and `observe.rs` gives both parts to `stage::precip_view(snow, rain, air)`, so sleet (w3 3.7) follows the physics split.
- we-sim: `state::Relation` has `Husband` but no `Wife` and no neutral `Spouse`, so genesis maps "wife" and "spouse" to `Husband` (the person's own sex still holds the gender). Wanted: `Relation::Spouse`, or `Wife`.
- we-body: `Body::hold_in_water(by)` returns nothing. w3 3.12.4 wants a failure cause (`hold_failed{cause}`). we-world checks the causes itself (`self`, `not_in_water`, `holder_unable`, `held_by_other`) before it calls. Wanted: `hold_in_water(by) -> Result<(), HoldError>` with the body's own reasons (grip, strength).
- we-acts / we-world: the free-act family MET (w3 3.12.3 `act.met = max(family_met, act.met)`) is not handed back by the family dispatcher, so a running free act ticks the body at the verb's MET only. Wanted: the attempt's MET (`cost::attempt_met`) on the family outcome, so the dispatcher can return it with the seconds.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 2 - events carry their own instant (we-sim `advance_timed`, `Engine::log_sim_at`); checked by `tests/determinism.rs` (the log never goes back in time, a long skip is spread over its days).
- RESOLVED: pass 5, `Relation::Wife` / `Relation::Spouse` exist in we-sim; genesis maps "wife" and "spouse" to them and the `Husband` workaround is removed.
- OPEN: item 1 (`WhereaboutsRegistry` and `snapshot()`), items 3-9, and item 10 (speed: 150 Active people cost about 25 s per 30 days in a release build, a Background year about 110 s; the target of DECISIONS 10 is far away).

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - the snapshot now contains the whereabouts registry directly (pairs serde); the pack_state / unpack_whereabouts workaround is gone; `SNAPSHOT_FORMAT = 2`; goldens re-blessed.
- RESOLVED: item 9 - uniform `DOMAINS: &[Domain]` / `KIND_AUDIENCES` at every crate root; `tests/workspace.rs` lists all 22 crates and checks uniqueness.
- RESOLVED: we-cli review items (advance defers, read-only open, version and world-key checks, GodView::sky_at).
- OPEN: items 2-8 and 10 (events instant, polity facts for genesis worlds, SceneActor builder, place-graph owner, fight options, Facts builder, cosmos->hazards adapter, speed).

## Integration round 3 status (2026-12-20)

- RESOLVED: item 8 - typed adapter `impl From<&we_cosmos::assembly::CataclysmPlanet> for we_hazards::cataclysm::PlanetInput` (we-hazards now depends on we-cosmos); the serde re-read in `genesis::oracles` is gone. Finding: the old re-read always failed (a cosmos volcano has `caldera: bool`, VolcanoInput has `kind` and denies unknown fields), so every planet world ran without a cataclysm schedule and only logged the gap `world.cataclysm.adapter`. Test `the_cosmos_record_converts_field_for_field_and_validates`.
- RESOLVED (status corrected): item 2 (events carry their instant) was done in round 1 (`advance_timed`, `Engine::log_sim_at`); round 2 listed it as open by mistake.
- RESOLVED: we-cli life stage per species - `Embodiable.life_stage`, `we_world::life_stage(or, species, age)`, `GodView::life_stage(pid)`, from the species timing of the biosphere (template human 12 / 18 / 55 otherwise); test `candidates_carry_the_life_stage_of_their_own_species`.
- RESOLVED (finding from the demo): a scene opened in a house struck by lightning up to 30 days before lit a fresh room fire (`hazard_fires` read `HazardLedger.burning`, kept for `ledger_days`), and the household died of heatstroke at 6-13 C air (extra heat 9 kW). `BurningPlace.until` (end of the fire event) and `BurningPlace::burning_at`; `we_links::fire::acts::hazard_fires` skips a burnt-out place.
- NOT MET: item 10 (speed; was marked PARTLY here, corrected in integration v3, finding E1: the target misses by 2-3 orders of magnitude, numbers in the v3 section below). Done in this round: cataclysm queries: `candidate_chains` filters events by reference (no clone of every event of the 200-year lookback) and tests the latitude gap before the full distance; `CataclysmWorld::day_at` answers the daily step in one scan instead of four. Same results (fingerprints unchanged, test `a_day_query_finds_every_node_the_samples_find`). Release: 30 days of seed 42 (9 people) take about 6.8 s, of which about 2.9 s is the first cataclysm query of a process (building the chains of 200 years); a 40-person year with `run --live` takes about 65 s.
- OPEN: items 3-7 (polity facts for genesis worlds, SceneActor builder, place-graph owner, fight options, Facts builder) and the pass 2-5 additions.

## Integration v3: act registry cache (spec-acts ACTS-10)

- RESOLVED: the act families, their merged catalogue and the free classes are built once per engine (`dispatch::ActsSetup`, held as an `Arc` on the `Engine`, built at genesis and on open; a failed build is `GenesisError::Acts`). Tests `a_free_act_reads_the_family_state_of_the_engine_registry`, `free_acts_leave_no_state_in_the_cached_adapters`.
- OPEN (tracked here, owner: whoever wires family staging or the land store): the second half of ACTS-10. The cache is never serialized, so it is sound only while the adapters keep nothing past one act. Today nothing in the world stages typed facts, drains residues, takes social typed runs, or calls `MaterialFamily::daily_to`, so the adapters stay empty. When that is wired, the `LandStore` (and any staging that outlives one act) must move into `WorldState` and the snapshot, with the adapter loaded from it (`set_land_store`) before an act and read back after it. Until then the dispatcher checks `ActsSetup::held_state` after every free act and records the gap `world.dispatch.held_state` if an adapter keeps anything.
- OPEN: C1 props (`props: Vec::new()` in `act_facts` / `dispatch_free_in`) and we-acts `advance_processes` in the world loop are assigned to the acts-thing-props and acts-processes chunks.

## Integration v3 status (2026-12-21)

- NOT MET: item 10 / DECISIONS 10 (about 2 000 people, 1 simulated year, under 60 s on one core). Measured on
  this branch in a release build of `we` (user CPU; the machine had a load of 13-21, so wall times are noisy):
  - seed 42, 9 people: `we new` 3.8 s; `we run --days 30` (Active) 12.9 s for 12 738 events, about 150 s per
    simulated year; `we run --days 365` (one long skip, Background) 36.9 s. Even the 9-person default world
    misses the 60 s year.
  - seed 42, 200 people: `we run --days 3 --live` 11.4 s, of which about 4.3 s is opening the save, so about
    7 s per 3 days, about 850 s per simulated year.
  - From the audit (finding life:WB-09, same build line): 2 000 people, 1 day live: 157 s (about 57 000 s per
    year, about 960 times the target); 2 000 people, one Background year: stopped after 13 min 38 s of CPU with
    no result. Cost grows about as n^1.8 from 200 to 2 000 people.
  - Structural causes, each its own finding: every resident is materialised (life:WB-10), a FamilyRegistry /
    ActsCatalog was rebuilt per act (spec-acts:ACTS-10; fixed by the act registry cache above, not re-measured), perception and talk are O(n^2) per tick. No benchmark
    test with the 60 s budget exists yet: at the present speed it would run for hours.
- PARTLY: finding truth:T6 (slow open, slow tests).
  - Measured (release, phases timed inside `Engine::open`): opening a closed save replays nothing; the cost is
    re-deriving the oracles from the seed. Seed 42 / 9 people, fresh save: `Record::open` 0.09 s,
    `genesis::derive` 3.35 s, oracles 0.02 s, reading the log 0.1 s, replay 0 s. 200 people after 3 days
    (39 197 rows): `Record::open` 0.34 s, `genesis::derive` 4.3 s, reading the log 0.44 s, replay 0 s. The
    finding's cause "persist.rs replays every input row on open" holds only for a save that was not closed (it
    replays from the last snapshot, written every `snapshot_every_rows` = 50 000 rows, at a save point and at
    a clean exit, as ARCHITECTURE.md 10.2 says).
  - Fixed: the load read the whole log a second time and kept a copy of every row in memory to find the planet
    record and the replay cut. It now reads only the rows after the mark of the loaded snapshot
    (`Record::last_snapshot_seq`, new in we-core) and finds the planet record by scanning from the start and
    stopping at the first hit (a planet row that does not decode is now `LoadError::Drift` instead of being
    skipped). Tests `tests/persist.rs::opening_a_closed_world_reads_its_log_once_and_replays_nothing` (the old load
    read 677 rows of a 338-row log) and `a_planet_record_that_does_not_decode_is_drift_naming_the_row`.
  - OPEN, needs a decision: the remaining open cost is `genesis::derive` (planet assembly and the genesis year
    search), which ARCHITECTURE.md 8.1 rebuilds from the seed on every load ("Derived oracles ... no: rebuilt
    from the seed"). Caching the derived planet in the save would be a spec deviation (DECISIONS.md entry
    needed); otherwise the fix is a faster `assemble_world` (we-cosmos / we-life).
  - OPEN: test time. `tests/determinism.rs` is dominated by `people_age_are_born_and_die_over_a_year`
    (8 seeds x 40 people x 400 days, already one thread per seed); it is simulation cost (item 10), and
    shrinking the seed set or window would weaken the birth/death checks. `[profile.test]` is already
    `opt-level = 1`; a higher level trades build time and memory (the build limits of wecargo) for test time,
    a workspace decision for the owner.

## Integration v3: goldens v3 (golden matrix, ARCHITECTURE 11.6)

- OPEN (spec deviation, found by tests/golden_matrix.rs): a far long skip (over `far_threshold_years`)
  demotes every site to Statistical, and then nothing of ARCHITECTURE 7.2 runs for them: `we_sim::daily::rollup`
  and `rollup_with` skip Statistical sites (no `Rollup` / `RolledUp` row, no `grow_population`), no polity or
  planetary tier runs (the 999-year window of seeds 1 and 2 has no weather, hazard or polity rows), and only
  `settle_deaths` acts, so all 8 persons die. The +1000 y matrix keys pin this thin end state. Fix belongs to
  we-sim (Statistical tier) / we-world (`Engine::long_skip`); the matrix window then needs Rollup and tier events.
- OPEN (aarch64 only): ARCHITECTURE 11.6 asks the matrix to match on x86_64 and aarch64 and in debug and release.
  Debug == release is covered by the `default` and `release-goldens` stages of `scripts/check.sh`, which compare
  against the same json (checked by hand before; release-goldens passed through
  the script on 99de8ab, 2026-12-25, in 194 s, compilation included).
  There is no CI service, so the script has to be started. No aarch64 machine was available for the other match.

## Full test run: gaps outside scripts/check.sh

- OPEN: ARCHITECTURE.md 11 plans `#[ignore]` wall-clock budget tests for planet generation, one simulated day of
  a 500-person settlement and a 20-fighter moment. None exists and no budget numbers are set. The only budget
  test is `performance_targets` in we-sky, so a passing `ignored` stage says nothing about these three. The
  DECISIONS.md item 10 target (2,000 people, 1 year, under 60 s) has no benchmark test either (item 10 above).
- OPEN, needs a clippy run: ARCHITECTURE.md 11 plans clippy bans on `std::time::SystemTime::now` and
  `std::env::var`, but clippy.toml has neither. Add both to `disallowed-methods`, with a justified allow in the
  test code that uses them (`tests/common/mod.rs`, `tests/check_script.rs`), and then drop the "planned but not
  yet" wording from ARCHITECTURE.md 11.
- OPEN, needs a decision by the owner: ARCHITECTURE.md 11 and crates/README.md (the section on `scripts/check.sh`)
  say to run `cargo fmt --check` by hand, but the tree fails it before any new change: 549 of the 612 `.rs` files,
  in all 23 crates, differ from the default style (counted with `rustfmt --check -l`,
  rustfmt 1.11.0, edition 2021; the repo has no rustfmt.toml). Until this is settled, a failing `cargo fmt --check`
  says nothing about the change under test. Options:
  - one format-only commit for the whole workspace, made when no other branch is open (it touches almost every file
    and would conflict with parallel branches); after it the check can become a stage of `scripts/check.sh`;
  - a rustfmt.toml close to the style in use. It does not replace the format commit: `max_width` 100, 110 or 120,
    each with and without `use_small_heuristics = "Max"`, still left 522 to 565 files different (tried when 545 of 610 differed);
  - drop the `cargo fmt --check` step from ARCHITECTURE.md 11, crates/README.md and the header of
    `scripts/check.sh`.

## Integration v3, coordinator round 1 status (2026-12-24, chunk r1-names)

- CHANGED: opening a save with a changed configuration commits a snapshot with the `Resumed` row, and a rollback to
  a save point of another configuration commits one with the `RolledBack` row. Before, the current snapshot kept
  the old configuration, so an unclosed save replayed the later rows under it. Tests in tests/persist.rs:
  `a_changed_config_is_stored_when_the_save_is_opened_with_it`,
  `a_rollback_to_a_save_point_of_another_config_stores_the_config_of_the_engine`. If the commit of the
  `RolledBack` row fails (`RollbackError::Commit`), the snapshot stays due and the retry before the next input
  writes it. Tests in src/persist.rs:
  `the_retry_of_a_failed_rollback_commit_stores_the_config_of_the_engine`,
  `a_due_snapshot_with_the_largest_row_limit_does_not_overflow_the_row_count`.
- CHANGED: `Engine::open` compares the derived home site and genesis year with those of the save. A `sim` override
  that moves them is refused with `LoadError::WorldKeys`; the same difference under the saved `sim` is
  `LoadError::Drift`. Test: `a_save_whose_home_or_year_is_derived_differently_is_refused` (src/persist.rs).
- CHANGED: an engine from `Engine::open_read_only` refuses a rollback (`StoreError::ReadOnly`) before the rewind.
  Test: `a_read_only_engine_refuses_a_rollback_before_the_rewind` (src/persist.rs).
- OPEN: `Versions.data` is the constant `canon::hash128(b"we-world.data.v1")` (`data_hash` in
  crates/we-world/src/engine.rs), not a hash of the embedded tables (ARCHITECTURE.md 10.1). Editing any embedded
  table except we-names meanings.tsv (covered by `names_generator`) without bumping it lets `Engine::open`
  accept an old save and replay its tail on new data.
  - Needed: each crate with embedded tables (we-acts, we-acts-material, we-acts-social, we-environ, we-planet,
    we-society, we-names) exposes them as `we_core::data::Embedded` items, and we-world computes
    `Versions.data` with `we_core::data::data_hash` over all of them.
  - Done when: a test shows that a changed table text changes the stamp, a test shows that every
    `include_str!` table used outside tests is in the list, and a save with another data stamp is refused with
    `VersionMismatch`. Until then the constant is bumped by hand with every table change.

## r1-body-wiring status (2026-12-25)

- DONE, not yet built: `pending_seconds` uses `Body::timing_view` on the scene's ground and light instead of its own
  `TimingView` on flat dry ground (Pass 4 item); `outside_point` takes the site's slope.
- FIXED, not yet built: `surround::outside_point` wrote `EnvPoint.humidity` in percent (0..100), but the contract field
  is a share 0..1 (`EnvPoint::errors` checks `opt_share`) and every reader takes a share: `EnvPoint::body_env`
  (`BodyEnv.rh`; every scene body stood in saturated air), we-links fire/acts.rs (`fine_moisture_pct`) and water.rs
  (drying). Test `surround::tests::the_humidity_of_a_point_is_a_share`. Scene goldens may move; none was blessed.
  w3 3.6.1 now reads `rh: env.humidity?` with a note that the Python value was in percent; this is a unit note, not a
  DECISIONS.md deviation. `SNAPSHOT_FORMAT` was 5 on that branch: 4 is main's layout with
  `NameService::generator_hash` (r1-names), and saves of formats 3 and 4 both hold percent (test
  `a_save_with_humidity_in_percent_is_refused`). 5 is this humidity share;
  r1-space-place-graph raises the number to 6 (the snapshot stores the place graphs, `Percept.dist_m` and
  `Percept.place` in open scenes, the hazard step on the site place graph; test
  `a_save_without_place_graphs_is_refused`). A number main has already taken at the merge means the next free one.
- FIXED, not yet built: `outside_point` takes the footing of `we_sim::sky::OutsideGround` (the s09 3.16 `ground_at`
  verdict, so any lying snow is Poor; the 1 mm threshold `SNOW_POOR_MM` is gone) and makes it poor on a slope a walker
  slips on (test `the_footing_of_a_point_is_the_one_of_ground_at`). Scene goldens may move.
- DONE, not yet built: `outside_point` takes `we_sim::sky::OutsideGround` (s09 3.16 `ground_at` over `MOIST_H` hours; no
  mud while `sim.mud_rain_mm` is unset, s01 3.9, and then the gap `env.mud_rain_mm`), and `inside_point` gives a water
  place the surface ShallowWater, with Poor footing when deeper than the ankle (tests
  `the_rain_of_the_hour_makes_no_mud_of_its_own`, `the_ground_of_a_water_place_is_the_water`,
  `rain_makes_mud_in_a_scene_only_from_the_decided_threshold`, `a_body_tick_on_the_undecided_ground_outside_is_a_gap`).
  An unknown surface with a sign of older snow in the window is the gap `env.snow_cover` (`Engine::ground_gaps`, tests
  `frost_without_snow_in_the_window_leaves_the_snow_of_a_scene_undecided`,
  `a_body_tick_in_frost_leaves_the_snow_outside_undecided`). Both ground gaps are reported only for a scene outdoors
  (`Light::Outdoor`), at the environment refresh and in the body tick alike; the floor of a room is dry whatever lies
  outside. Without weather an outdoor scene keeps the slope of its site
  (test `a_street_on_a_hill_without_weather_keeps_its_slope`).
- DONE, not yet built: the open and `admit` build every scene person with `we_links::population::actor_of`; a newcomer
  now also brings his sleep, pain, needs and occupation. Scene goldens with an admission may move.
- FIXED, not yet built: food counts as sunlit only without any precipitation (test
  `a_place_under_falling_snow_is_not_sunlit`); `place.rain` is the rain part alone.
- DONE, not yet built: `Engine::load_speeds` sets `SceneActor.walk_ms`, `run_ms` and `swim_ms` of every person from the
  body, carried gear, ground and light of the scene and the scene posture, at the open, at admit and before the inputs
  of every moment; the constants 1.4 / 4.0 / 0.8 m/s of `SceneActor::person` no longer reach a world scene.
  `pending_seconds` counts the carried gear (`gear_kg`). An indoor scene without an env point has a level dry floor and
  unknown light (`body_env_in`). Tests: `an_approach_covers_the_metres_of_this_body_on_this_ground`,
  `the_speeds_of_the_cast_are_read_at_the_open_and_before_every_moment`,
  `carried_gear_slows_a_timed_step_but_not_hand_work`, `a_room_without_a_point_keeps_its_own_floor_and_light`.
- Expected golden failures of this branch: the list in requests/we-sim.md, "Goldens this branch moves". scenes.json may
  also move through the resolve order, where the seconds of an act break ties. None was blessed.
- OPEN: an indoor scene without an env point still gets the outdoor wind in the body tick.
- FIXED, not yet built: `MenuKind::Go` / `Leave` in the daily mode refuse a person whose body does not carry him
  (`Engine::go_road`: `Feel::Refused`, `body.posture`, 1 minute, not moved; test
  `control::tests::who_cannot_walk_does_not_go`). An offered exit without a known road is refused without a body reason,
  costs the minute and is the gap `world.go.road` (test `a_road_nobody_knows_is_refused_and_told`); the way starts at the
  place whose exits the menu offers (test `somebody_off_the_graph_walks_from_the_street`). A walk over open ground records
  undecided mud and snow (`Engine::go_ground_gaps`, test `a_walk_records_the_undecided_mud_and_snow`). A free act that
  carries him to another place follows the same road (test `a_free_act_to_another_place_takes_the_minutes_of_the_way`).
  A refused free act tells why (`FreeRun.refusal`, passed into `OutcomeView.refusal`): `body.posture` for a way his body
  cannot walk, otherwise the reason of the act pipeline (test `who_cannot_walk_is_told_so_by_a_free_act`). In a running
  scene a free act that leads out is refused with the cause `exit.by_leave` (tests
  `a_free_act_does_not_carry_an_actor_out_of_his_scene`, `a_refused_free_act_tells_its_cause_and_its_reason`). A free act
  that moved him records undecided mud and snow (test `a_free_act_to_another_place_records_the_undecided_mud_and_snow`).
  Goldens with a refused free act may move; none was blessed.
  In a scene he stays too, with the failed move `exit.cannot_walk`: `Engine::cannot_walk` reads the body and not
  `walk_ms`, and before the links resolve, so he keeps his position and does not count at the door (tests
  `who_cannot_walk_does_not_leave_the_scene`, `who_cannot_swim_leaves_deep_water_and_who_cannot_walk_does_not`,
  `who_cannot_walk_does_not_hold_the_door_against_a_healthy_leaver`). Who is held at the exit is told so (test
  `who_is_held_at_the_exit_stays_and_is_told`). DECISIONS.md 26.
- DONE, not yet built: a scene without an env point reads the ground outside once per step of a moment for its whole
  cast: once for the speeds (`load_speeds`), once for the resolve order (`moment_order`, only when a decided act is timed or
  something is said) and once for the body tick; a scene with its own point does not read it in these steps (test
  `a_moment_reads_the_ground_outside_once_for_the_cast`).
- FIXED, not yet built: the trace of rain in a snowfall is not heard as rain (`ambient` uses `wetting_rain`; test
  `rain_starts_with_a_sound_and_snow_does_not`).
- DONE, not yet built: `load_speeds` also stores the mover of the body (`SceneActor.mover`), and the fight moves by it, so
  spent effort, old wounds and a tourniquet count there too (test `the_fight_moves_at_the_speeds_of_the_body`).
- OPEN: `Scene.diag` has no reader in we-world, so link gaps such as `space.no_walk_speed`, `fight.no_ground` and
  `hazards.wound_invalid` are lost when the scene closes (spec/w2-world-links.md 5, "Ledger / diagnostics"). Handing them to
  `Engine::gap` needs `WorldState::gap` and `Engine::gap` to take a `Cow<'static, str>` code. Two traps: we-links
  creatures.rs reads `beast.wants_fight` back from `Scene.diag` to tell an attack once, so the list must be copied and not
  drained; and several gaps have the scene key as subject, so `WorldState.gaps` would grow with every scene.
- OPEN: a done free act reaches the links under its full class id (`violence.flee`, `motion.run`,
  `violence.surrender`), but we-links space.rs and society.rs read the bare verbs `flee` / `run` / `surrender`. So a
  valid free flight moves nobody and a valid free surrender makes no Captive event. Wanted: translate the class where
  scene.rs records the free act (violence.flee -> flee, not the delegate verb run), with a test in a Chase scene. Check
  first that the attempt comes back done in a scene.
- FIXED, not yet built: a refused free act no longer reaches the links as a verb, so a refused `flee` moves nobody (test
  `a_refused_free_flight_moves_nobody`). Scene goldens with a refused free act may move.
- DONE, not yet built: a rollback to a save point of another snapshot format is `RollbackError::VersionMismatch`, in the CLI
  exit 3 and code `version_mismatch` (tests `an_older_snapshot_layout_is_a_version_mismatch`,
  `rollback_errors_keep_version_and_verification_apart`).
- OPEN: `surround::under_water` keeps its own copy of the deeper-than-the-ankle rule of `ground_at`; sharing it needs the
  body height in `inside_point`.
- FIXED, not yet built: the gap `world.observe.lux` (a decision in a light nobody knows) belongs to the applied decision
  (`Engine::note_unknown_light` from `apply_intent`, `wait_inner` and `defer_inner`), no longer to the look, which is not in
  the log. A wait or a deferral after a look replays to the same gaps (tests in `observe::view_tests`:
  `an_intent_in_unknown_light_records_the_gap_and_replays_it`, `a_wait_in_unknown_light_records_the_gap_and_replays_it`,
  `a_deferral_in_unknown_light_records_the_gap_and_replays_it`, `a_look_before_a_decision_leaves_nothing_in_the_world`).

## r1-space-place-graph status (2026-12-25)

- RESOLVED, not built: item 5 (REQ-WORLD-5) - the site graph stays owned by we-world and reaches we-sim through `GraphRoads` and
  `WorldOracles::place_graph`; `Address` is the one of we-contracts (DECISIONS.md 32), and `we_sim::homes::Address` named in
  item 5 no longer exists.
- RESOLVED, not built: `pending_seconds` takes its seconds from `we_links::timing::PersonTiming` and no longer builds the
  `TimingView` itself (DECISIONS.md 35).
- OPEN, we-contracts / we-society: `HomeSetup.address` is free text built from the street name (we-society engine.rs), while
  the homes of the world have a typed `Address` from `we_sim::homes`. The two do not name the same dwelling. Wanted: an
  `Address` in `HomeSetup`, used by `homes::plan` for the head; it moves goldens.
- OPEN: nothing in production stages `Staged::Things` or `Staged::Violence` with `timing` from
  `we_links::timing::WorldTiming` (requests/we-acts-social.md, r1-space-place-graph).
- OPEN, owner: the places of the site graph have no display name, so a bare occupation ("smith") is no label of a workplace;
  its key "work.smith" is.
