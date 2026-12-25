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
   Status 2026-12-25: the builder half is DONE as `we_links::population::actor_of(st, or, pid, pos, first)`, used by
   `open_scene` and `admit` (gear and ties are loaded by we-world). OPEN: the fold-back of the scene body state at close.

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
- we-body: a public `TimingView` builder from a Body (`Body::timing_view(ctx, params)`). we-world builds it itself for `action_seconds` in the resolve order (walk speed from `locomotion::speed_ms` on flat dry ground, `rise_seconds`, `arousal.fine_motor`, `exertion::max_force_n`).
- we-body / we-perception: a `Body -> SensesBodyView` builder. we-world fills age, alcohol, pain, fatigue and sleep for the seating acuity and leaves the rest as gaps.
- we-links: `SceneItem::from_item(&we_contracts::items::Item, holder)` and a scene-end fold-back of scene items into the world item registry. we-world now loads the cast's gear (hands, worn, carried) into `Scene.items` and `SceneActor.hands` at scene start and admit; hand transfers (draw/stow ready_s) are still not modelled.
- we-contracts: `Speech.to` for a visitor behind a closed door. we-world uses a Stranger handle of the visitor in `Observation.pending` (kind Request, what "open_door") so that a controller can address him.

## Pass 5 (we-world, review fixes)

- we-links: `Scene::advance_clock` accumulates `seconds += step_s` (and derives `minute` from it), which drifts for non-integer steps (600 steps of 0.1 s give 60.00000000000058). w3 invariant 1 says `t_s = moment * step_s`, never accumulated. Wanted: `seconds = moment as f64 * step_s` and `minute` from that. we-world no longer reads `Scene.seconds`: the Time end rule uses `moment * spec.step_seconds()`.
- we-sim: `WeatherSample` has only `precip_mm_h`, with no snow/rain split, so the w3 3.7 precipitation words (sleet when `snow/pr >= 0.5` above 0 C) cannot use the physics split. we-world implements the full rule in `stage::precip_view(snow, rain, air)` and passes all precipitation as rain (frost still gives snow). Wanted: `snow_mm_h` (or `snow_share`) on `WeatherSample`.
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
- OPEN: ARCHITECTURE 11.6 asks the matrix to match on x86_64 and aarch64 and in debug and release. Debug and
  release were checked by hand (both pass against the same json); there is no CI config in the repo to enforce
  it, and no aarch64 machine was available.


## Integration v3, chunk r1-hazards-places (2026-12-25)

Read from the code only; nothing of this was built or run yet.

- RESOLVED: a world saved between the loss of a home (local midnight) and the next standard midnight. Opening it
  rebuilt the place graphs at once, so the reopened world went another way than the one that ran on. The snapshot now
  carries the graphs in use when the state has moved on from them (`Snapshot.places`), and a load rebuilds none. Test
  `a_reopened_world_keeps_the_places_of_a_home_just_lost`.
- RESOLVED: `we verify` did not look at the snapshot format, so it passed a save this build refuses to open. It now
  reports the problem `version_mismatch` with exit 3, with and without `--replay`, and the numbers in
  `versions.snapshot_format: {save, engine, match}`. The format is compared only when the log and manifest.json agree and
  name this build. A snapshot whose format cannot be read is the problem `snapshot`, a save without a snapshot the problem
  `empty` (both exit 2, the texts in `snapshot_errors`). Tests
  `a_save_of_another_snapshot_format_exits_with_the_version_code`, `a_save_without_a_snapshot_fails_verification`.
- RESOLVED: in a long skip the place graphs stayed those of its start, so who was rehomed inside it was still judged in
  the ruin. The second loss itself is covered by `we_sim::hazards::home_on` (test
  `who_was_rehomed_in_a_long_skip_can_lose_the_next_home_in_it`). `Engine::long_skip` now folds once
  (`we_sim::daily::fold_timed`, test `a_long_skip_over_the_catch_up_horizon_still_folds`) and refreshes the graphs at
  every standard midnight of the rest (test `the_place_graphs_follow_the_homes_inside_a_long_skip`). The links daily and
  the due act effects of the folded days are done at the end of the fold (`Engine::clock_moved`), also with
  `sim.max_catchup_days` 0, where the fold ends on the target and no daily slice follows (test
  `a_long_skip_folded_to_its_end_runs_the_links_daily_and_the_due_effects`).
- MERGE RULE for `SNAPSHOT_FORMAT` 4: main already uses 4 for the names round (merge 8f1916c), and other branches claim
  4 or 5 for other layouts; git does not always report a conflict on the constant. Each later merge, this one included,
  takes the next number free on main and adds what changed to the doc comment of the constant (we-world engine.rs), to
  DECISIONS and to requests/we-sim.md, "goldens", which also has the command that lists who claims which number.
  Main also has the code of the refusal, not only the number: `SnapshotError` and `Snapshot::decode`
  (we-world engine.rs), `RollbackError::VersionMismatch` (error.rs), `SnapshotRefusal` and `decode_for` (persist.rs),
  `snapshot_format(&Value)` (we-cli store.rs) and the `version_mismatch` problem of `we verify`. Keep main's
  implementation. Drop ours: `SnapshotReadError` with its two `From` impls, `read_snapshot`, the public
  `engine::snapshot_format`, and our second `RollbackError::VersionMismatch` (keeping both does not compile). Move our
  tests onto main's API: `a_snapshot_of_another_format_is_refused_by_its_format`,
  `a_rollback_refusal_keeps_the_format_mismatch_apart`, `a_save_of_another_snapshot_format_is_a_version_mismatch`,
  `an_older_save_point_is_refused_by_its_format_on_rollback_and_open` and the we-cli ones. `Snapshot.places` and
  `Engine::load_snapshot` without a refresh are ours and stay.
- OPEN, owner: NPCs flee from a fear of 60, but the first fear state shown (Shaken) starts at 70 (DECISIONS 24).
- OPEN, owner (DECISIONS 24): the fear of the daily hazard pass does not interrupt a controlled person who is busy outside
  a scene. `hazards::break_off` covers only `ControlKind::Npc`, and `needs_decision` waits for `plan.busy_until`, so the
  fear has usually calmed by the next decision point. If the owner wants the interruption: `Engine::next_instant` must
  also stop at the next local midnight of the site of each busy controlled person (a check after `advance_world` alone
  comes too late, the slice runs on to the standard grid), and `break_off` must cover living `ControlKind::External`
  people outside scenes, squads and custody without widening `agents::actors`. The player's half of we-sim
  `fear_breaks_off_only_what_the_npc_loop_drives` and `f4_a_panic_wakes_a_sleeping_body` changes with it. Test wanted: an
  attached sleeper and a household fire at local midnight; `run_until_decision` stops at that minute with Panic and a
  `flee` row, also for a scripted controller.
- OPEN (we-world / we-links): flight from fear in a scene without a fight. A person who enters in Panic (stored fear
  from 90), or panics there, flees only a fire or its heat: `we_links::attend::utility_policy` knows only `FireFlee` and
  `FireStepAway`, and `NpcPolicy::utility` adds its weight `flee` to Leave and Retreat rows only while the menu has an
  enemy. With neither fire nor enemy they do not flee (an NPC without a controller waits). In a fight Panic already
  forces the flight (s10 5.4). Wanted: in Panic the person leaves the scene by an exit, for both drivers, with a test
  (stored fear 90, daily scene, no fire, no enemy: the person leaves). s07 8.5 describes the present state and is to be
  updated with it.
