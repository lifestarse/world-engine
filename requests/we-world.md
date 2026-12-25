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
   Status: the builder is DONE, do not write a second one:
   `we_links::population::actor_of(st, or, pid, pos, now) -> Result<SceneActor, ActorError>`, called by
   `Engine::load_actor`. Still OPEN: `SceneActor.literate` and the fold-back (section "Review pass 1 of chunk
   r1-dead-won" at the end).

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
- we-body / we-perception: a `Body -> SensesBodyView` builder. we-world fills age, alcohol, pain, fatigue, sleep and the wound functions of eyes, ears and head, for the seating acuity only, and leaves the rest as gaps.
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
- OPEN: items 3-7 (polity facts for genesis worlds, SceneActor builder, place-graph owner, fight options, Facts builder) and the pass 2-5 additions. Since then the builder half of item 4 is done, see the r1-dead-won section below.

## Integration v3: act registry cache (spec-acts ACTS-10)

- RESOLVED: the act families, their merged catalogue and the free classes are built once per engine (`dispatch::ActsSetup`, held as an `Arc` on the `Engine`, built at genesis and on open; a failed build is `GenesisError::Acts`). Tests `a_free_act_reads_the_family_state_of_the_engine_registry`, `free_acts_leave_no_state_in_the_cached_adapters`.
- OPEN (tracked here, owner: whoever wires the land store or the element ports): the second half of ACTS-10. The cache is never serialized, so it is sound only while the adapters keep nothing past one act. Staging and routing are wired (spec-acts ACTS-1): `dispatch/typed.rs` stages food, craft, body care and trades acts (`MaterialFamily::stage_next`), `dispatch/social.rs` stages play/art/faith acts and takes their typed runs (`SocialFamily::stage`, `take_outcome`), and `dispatch/residue.rs` drains the residue right after the attempt through a `ResidueRouter` into `WorldSink`; deferred effects wait in `ActsExt.router`, which the snapshot holds. After every free act the dispatcher checks `ActsSetup::held_state` and records the gap `world.dispatch.held_state` if an adapter keeps anything. Still missing:
  - Land: nothing stages land acts or calls `MaterialFamily::daily_to`, so the `LandStore` stays empty. Whoever wires it must move the `LandStore` into `WorldState` and the snapshot, load the adapter from it (`set_land_store`) before an act and read it back after.
  - Elements: the world has no `ElementPort` and passes none to the router, so a port effect ends as the gap `world.acts.residue`; element acts are not staged (requests/we-acts-material.md 11).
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

## Review pass 1 of chunk r1-dead-won (C6)

- OPEN: the daily menu never offers hide, lie or wrestle. `Engine::build_observation` takes its rows from
  `we_sim::action::menu`, which judges every verb without an opponent, so a contest verb is always refused with
  `versus.none` and skipped. Wanted: one row per contest verb and present person,
  judged and run with the same request: the person is both `target` and `versus` (without `versus` the judge
  refuses, w1 3.7.3), tested through `build_observation` plus a submitted intent. `Engine::apply_intent` must then
  set `versus` too, and show a contest that was held and lost (`Outcome.check` has `won` = false) as
  `Feel::Partial`, not `Feel::Refused`. No code for this exists in we-world until the menu offers the rows. Sources
  that are missing: a distance between persons at one place (`Signal.distance_m` is required and the daily mode has
  none), the light at the place handed to `we_sim::action::contest_after` as `env` (it passes none;
  `Engine::act_lux` computes it in we-world), and the plausibility and evidence of a claim; without them the
  defaults of w1 3.7.1 step 5 hold. The NPC side does not reach a contest either: the we-mind request builders
  (`agency/queue.rs` pick, `agency/choose.rs` `Chosen::request`) never set `versus`. Needs a choice first: up to 3 x `SEEN_MAX` rows compete for a menu of `can_max` rows,
  and w3 3.10 does not list these verbs. It changes the menu order and so possibly the controlled-scene goldens.
- OPEN: the marks a contest leaves have no reader. `Marks::held_by`, `holding`, `hidden_from`, `forced_of` and
  `caught_lies` are called only by tests. Wanted: a held person cannot leave, a hidden one is neither shown nor a target.
  The marks need an end first: there is no `release` verb, `Marks::sweep` keeps grabs and hidden, the close of a scene
  clears nothing, `release_out_of_reach` drops the grab without an Effect, and moving away ends no concealment.
- OPEN: `we_sky::events::events_between` has no consumer (p3 8). Wanted: a caller in the daily pass with the
  Subscriptions and its errors as gaps; it needs a Calendar from the WorldOracles.
- RESOLVED (not built): genesis stores the starting facts under the keys, confidence and importance of s08 3.21
  (`home.city`, formerly `home.settlement`; `home.address`; `work.occupation`; test
  `starting_facts_are_rows_of_the_seeding_table`), and the daily pass keeps them alive (`we_sim::daily` own_life).
- RESOLVED (not built): `Engine::defer_waiting` settles after each deferral, as the replay of each `Deferred` row does
  (test `deferrals_in_two_scenes_due_at_one_instant_are_replayed`).
- RESOLVED (not built): a scene moment made ready before another controller's decision or deferral has its own row,
  `WorldEvent::MomentReady`, and replay settles before the inputs that follow it (persist.rs tests
  `a_moment_made_ready_before_a_scripted_walk_is_replayed_before_it`,
  `moments_made_ready_before_a_deferral_are_replayed_before_it`). The golden `fight_scene_events` counts these rows
  and needs a reviewed bless.
- RESOLVED (not built): at a decision point of the daily mode the bodies of the person and of those at his place stand
  at the clock (`Engine::bodies_to_clock`; control.rs tests `who_is_asked_after_a_night_finds_the_bodies_at_the_clock`,
  `a_taken_body_is_awake_whenever_it_is_asked`, `two_of_one_house_taken_at_night_are_both_awake`); who sleeps from
  exhaustion or by his own choice is not asked before that sleep ends (test
  `who_sleeps_from_exhaustion_is_not_asked_and_does_not_walk`; DECISIONS.md 30).
- OPEN: an observation away from a decision point still reads bodies at their last daily step (own needs and signs,
  and who is seen asleep): looking steps nothing.
- RESOLVED (not built): who leaves a scene takes his captivity with him at once (`we_links::society::leave`, test
  `a_leaver_takes_his_captivity_as_it_stands_with_him`), and the body tick leaves a bound captive sitting.
- RESOLVED (not built): `SNAPSHOT_FORMAT` is 5 (4 is `names_generator` on main). Older saves are refused by their
  format number on open (`LoadError::VersionMismatch`) and on rollback, with no migration, for two reasons:
  `SceneRun.busy` holds only the verb now (the time left is the process's own), and act checks and contests roll
  under `act_key`, so the rows after an older snapshot would be replayed with other dice. Tests
  `a_format_3_snapshot_is_refused_by_its_format`, `a_running_act_in_the_old_saved_form_is_refused`. The fingerprint
  goldens move with the format number and need a reasoned re-bless.
- RESOLVED (not built): a sleeper woken in a scene (words, vibration, touch) wakes in his we-body Body too
  (`Engine::wake_bodies`, test `a_sleeper_woken_in_the_scene_is_awake_in_his_body`), and the sleep phase of the
  scene comes from the body (`population::load_sleep` at the open, at `admit` and after each body step; tests
  `a_sleeper_brings_his_sleep_phase_and_his_drink`, `one_who_falls_asleep_in_the_scene_gets_a_sleep_phase`).
- RESOLVED (not built): an observation at a decision point that was answered with defer, wait or autopilot was not
  replayed, so later handles could name other entities after a reopen. It is an input row now,
  `WorldEvent::Observed` (tests `an_observation_answered_with_defer_or_wait_is_replayed`,
  `an_observation_of_a_scripted_controller_is_replayed`).
- OPEN: a newcomer admitted to a scene gets no social profile (`SocietyScene.prof`) and no morale stress, and his
  unfinished hand moves are not loaded. His sleep debt and blood alcohol, like those of the cast, are read once and
  not refreshed during the scene.
- OPEN, needs a decision: `Scene.diag` (every we-links `s.gap`, e.g. `hazards.no_site`, `hazards.no_weather`,
  `water.pour_no_quench`, `body.no_needs`) is never forwarded to `Engine::gap`, so these faults appear neither in
  `st.gaps` nor in the event log. The list also holds ordinary notes (`beast.wants_fight`, `hold.no_flee`,
  `society.order_unheard`, `approach.walk`, `process.stop_refused`), so first decide which codes are faults. Forward
  without emptying the list: `creatures.rs` reads it back through `has_gap_for`.
- OPEN: work a trades act leaves to another class (chained step, delegated shift) or an engine error is now named in
  the gap `world.acts.residue` ("class:ref:step"); no runner executes those steps yet.
- RESOLVED: the builder half of item 4 (listed as open in the round 3 status). `we_links::population::actor_of` is the
  only loader: `Engine::load_actor` calls it for the cast at the open and for a newcomer (`admit`). It loads wounds and
  languages too; gear and ties are added by `load_gear` and `load_ties`. Still OPEN in item 4: `SceneActor.literate` is
  not filled, and there is no fold-back of the scene body state into `we_body::Body` on close (requests/we-links.md: a direct one
  would apply wounds twice, since the wounds already go through `Scene.effects`).
- PARTLY: the pass 4 `SensesBodyView` row. `Engine::seat_sight` now also passes the functions of eyes, ears and head
  left by the wounds (`part_functions`; test `a_head_wound_lowers_the_sight_for_the_seating`). The view is still built
  in we-world; a `Body -> SensesBodyView` builder is still wanted.
- OPEN (w3 3.6.3): the senses of the body apply to the seating only. `Engine::seat_sight` keeps just
  `Senses.sight`; from moment 0 on the percepts of we-links use the constant `perception::SIGHT = 1.0` and
  `SceneActor.hearing_loss_db` of the body profile. A severity-4 head wound (eyes and ears 0.2) therefore seats a
  person nearer, but in the scene he sees and hears as if unhurt; age, alcohol and fatigue do not lower his sight
  there either. The gap `seat.wound` is also raised only for the cast at the open, not for an admitted person.
  Wanted: a sight factor and the wound hearing loss (-20*log10(ears)) on `SceneActor`, filled for the cast and for
  newcomers, refreshed when the body changes in the scene (body tick), read by `sight_of`, `sight_strength`, the
  gestures, speech and the chase, with a test on in-scene percepts. The profile's `hearing_db` must not be added on
  top of the age loss that `senses_of` already includes. Goldens will move.
