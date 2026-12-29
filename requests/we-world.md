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
   Status 2026-12-25: the builder half is DONE, do not write a second one:
   `we_links::population::actor_of(st, or, pid, pos, first) -> Result<SceneActor, ActorError>`, called by
   `Engine::load_actor` for the cast and for a newcomer (gear and ties are loaded by we-world). Still OPEN:
   `SceneActor.literate` and the fold-back of the scene body state at close (section "Review pass 1 of chunk
   r1-dead-won").

5. **we-sim / we-space: who owns the place graph of a site (see requests/we-sim.md 27, 28).** we-world derives a
   minimal graph per site in `places::site_graph` (street, market, optional water, one dwelling per address, one
   workplace per occupation) and fills `WorldOracles.roads` with `GraphRoads`. `we_space::graph::build_places`
   was not usable: it wants its own household / address types, not `we_sim::homes::Address`. Wanted: an adapter
   or the graph stored in `WorldState`.

6. **we-links / we-fight: no public list of fight options of an actor in a `Scene`.** Building `we_fight::Cx`
   needs the private ports of we-links, so the fight rows of a controller's menu are a fixed key list
   (strike or approach the nearest enemy, withdraw, flee, surrender, stand). Wanted:
   `we_links::fight::options_of(&Scene, ActorId) -> Vec<MoveOption>`.

7. **we-acts: no `Facts` builder from the world or a scene.** RESOLVED for a person (r1-act-facts-fields,
   requests/we-acts.md; act-facts-fields#43, merge 12f998f): `Engine::act_facts_without` (dispatch.rs) builds the facts from `(WorldState, PersonId)`:
   species, body, hands, load, things, place. `Engine::own_facts` does the same for a person in a scene, without
   the things that were dropped or wrested from him there. The species card starts from `we_acts::human_facts()`;
   `Facts::human()` is gone. Otherwise the facts are those of the world: an open scene reaches them only by the things its
   links moved. OPEN: facts for an actor of a scene who is no person (a beast); no act of his goes through the acts
   pipeline today.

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
- [CLOSED 28 Dec 2026, fix/r11-links: season, day and year come from the calendar of the planet.] we-sky / we-sim: no calendar oracle for the planet (its year length and seasons by latitude) is reachable from WorldOracles. PerceivedTime.season and day_of_year therefore come from the standard year ([unverified] in stage::calendar_view). Wanted: WorldOracles.calendar giving (season, day_of_year, year) at (lat, instant).
- we-fight: the options and the outcome need a Cx, which we-world builds by hand from we_links::fight::ScenePorts::of and FightCtx::new. Wanted: we_links::fight::{options_of(&Scene, ActorId), outcome_of(&Scene)} so that the ports and context stay in one place.

## Pass 3 additions

- we-sim / we-environ: the scene environment (w3 3.6.1) is built inside we-world (`surround::outside_point` / `inside_point`) from the planet's hourly weather and `we_sky::light::sky_view`, because `we_environ::env::env_of` needs a full `EnvCtx` (CellClimate, GroundCell, Indoors) that no oracle hands out. Daylight factors per `Light` class are [NEW] [unverified] constants here. Wanted: a WorldOracles hook `env_at(site, place, at) -> EnvResult<EnvPoint>` built on `env_of`, so hearths, cover, smoke and the real ground of the place are in it.
- we-environ: the water temperature window (w3 3.16 `temp_of`) is integrated in we-world (`surround::temp_window` / `water_temp_of`) with `WaterTempState::step_hour`, one weather hour at a time and cached per scene hour. The spec's optimisation (advance the next hour by one row, bounded LRU caches) belongs next to `WaterTempState`. Wanted: `we_environ::water_temp::temp_of(rows_fn, depth_m, flux, hour)` with that cache.
- we-environ / we-space: the street and district grids of the nearest-water search (w3 3.16) are not exported; we-world uses its own 5 x 5 grids (100 m, 1 km) [unverified]. Wanted: the grid the water place entered the place graph by.
- we-body: a fight faint is laid on with `Vitals::faint` plus a direct `unconscious_s = FAINT_ON_S`, and woken by clearing `loc_cause` (w3 3.15 body_faint). Wanted: `Body::faint_from_fight(at)` / `Body::wake_from_fight()` that keep the body's own event stream.
- we-links: `SceneActor.hands` is still not loaded from the world item registry (w3 3.13), and pending hand transfers (draw/stow ready_s) have no store. Wanted: a scene_start hook that fills hands, carried and worn from `WorldState` items, and a `hand_moves` map on the Scene.


## Pass 4 (we-world)

- we-sim: a sky for bare worlds is still absent by design (`sun_elevation` is None without a planet model). we-world now uses `EngineConfig.bare_lux` (constant overcast daylight, 10 000 lx in `EngineConfig::bare()`) for the scene environment and light. A `WorldOracles` light oracle (lux and sun elevation per site) would let bare worlds have a day and night.
- RESOLVED (merge 8161df5): we-body has `Body::timing_view(load_kg, env, reaction_ms, ctx, params)` and we-world `pending_seconds` uses it on the ground and light of the scene; the hand-built `TimingView` on flat dry ground is gone. See the r1-body-wiring section at the end of this file.
- we-body / we-perception: a `Body -> SensesBodyView` builder. we-world fills age, alcohol, pain, fatigue, sleep and the wound functions of eyes, ears and head, for the seating acuity only, and leaves the rest as gaps.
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
- PARTLY: we-cli life stage - `Embodiable.life_stage`, `we_world::life_stage(age)`, `GodView::life_stage(pid)`; test `candidates_and_the_god_view_give_the_same_life_stage`. Corrected in integration v3 (DECISIONS.md 41): on the human timing (12 / 18 / 55) for every species, because the person model gives everybody human ages; OPEN: the species' own timing comes with requests/we-sim.md item 41.
- RESOLVED (finding from the demo): a scene opened in a house struck by lightning up to 30 days before lit a fresh room fire (`hazard_fires` read `HazardLedger.burning`, kept for `ledger_days`), and the household died of heatstroke at 6-13 C air (extra heat 9 kW). `BurningPlace.until` (end of the fire event) and `BurningPlace::burning_at`; `we_links::fire::acts::hazard_fires` skips a burnt-out place.
- NOT MET: item 10 (speed; was marked PARTLY here, corrected in integration v3, finding E1: the target misses by 2-3 orders of magnitude, numbers in the v3 section below). Done in this round: cataclysm queries: `candidate_chains` filters events by reference (no clone of every event of the 200-year lookback) and tests the latitude gap before the full distance; `CataclysmWorld::day_at` answers the daily step in one scan instead of four. Same results (fingerprints unchanged, test `a_day_query_finds_every_node_the_samples_find`). Release: 30 days of seed 42 (9 people) take about 6.8 s, of which about 2.9 s is the first cataclysm query of a process (building the chains of 200 years); a 40-person year with `run --live` takes about 65 s.
- OPEN: items 4-7 (SceneActor builder, place-graph owner, fight options, Facts builder) and the pass 2-5 additions. Since then the builder half of item 4 is done, see the r1-dead-won section below. Item 3 (polity facts for genesis worlds), listed here before, is resolved: see chunk r1-society-port-planet below.

## Integration v3: act registry cache (spec-acts ACTS-10)

- RESOLVED: the act families, their merged catalogue and the free classes are built once per engine (`dispatch::ActsSetup`, held as an `Arc` on the `Engine`, built at genesis and on open; a failed build is `GenesisError::Acts`). Tests `a_free_act_reads_the_family_state_of_the_engine_registry`, `free_acts_leave_no_state_in_the_cached_adapters`.
- RESOLVED (merge 23694bf, integration v3 round 1, chunk r1-family-state-world): the second half of ACTS-10. The persistent state of a family (the `LandStore` of LAND_ANIMALS) is `ActsStore.family_state` in `WorldState.acts`, so it is in the snapshot: `MaterialFamily` implements `ActFamily::state` / `load_state` / `daily`, the dispatcher loads the stored states into the adapters before staging a free act (`ActsSetup::load_states`), the acts store loads and takes them back around its own hooks, and after every call (free act, long-act step, day upkeep) `Engine::settle_adapters` checks `held_state` against the stored state, records a family state that does not encode or decode as `world.acts.family_state` and empties the adapters (`release_states`). The day upkeep (`acts_day`) runs `ActsStore::daily` with a weather adapter (`DayWorld`, which finds the site of a plot with `open_site`). A place with unknown weather is the gap `world.acts.daily` and is skipped while the others tick; the day waits only when there are plots and the weather of no place is known (DECISIONS 49). A long skip runs the upkeep once at its end. Land field work (plow, sow, plant, weed, reap, thresh) is staged (`dispatch/typed.rs::land_typed`), judged by the land engine and not by the core primitives (DECISIONS 43), and done on the field every site now has (DECISIONS 44). A state fault is recorded once, under the act that met it, and an empty adapter state is no longer reported as held after a long act of another family. The residue of finished staged acts and of broken-off land acts lands at its due time (DECISIONS 47). Built and tested at 283626d, goldens re-blessed in c222104 (requests/we-acts.md, chunk r1-family-state-world). Tests `a_plowed_field_is_saved_with_the_world_and_ticks_every_day` (plow, save, reopen, two days on, equal to the world that was not reopened), `a_day_upkeep_without_weather_leaves_the_land_store_and_records_a_gap`, `a_long_skip_ticks_the_land_store_like_the_same_days_in_steps`, `a_long_skip_after_the_plowing_ticks_every_day`, `a_land_state_that_does_not_decode_is_a_gap_of_its_act_and_stays_stored` (DECISIONS 48), `a_family_state_fault_is_recorded_once_under_its_own_act`, `a_long_act_in_a_world_with_fields_holds_no_state`.
- OPEN: the other land classes (trees, forage, grass, water nearby, creatures, herds, carcasses, beast acts) are not staged: the world does not model those facts; each act of them records `world.acts.typed` and takes the generic path. A land act broken off early still credits its whole step to the plot.
- PARTLY: the elements family is staged by `dispatch/elements_typed.rs` and served by `dispatch/elements.rs` (DECISIONS 43, DECISIONS 45, DECISIONS 46). The facts the world lacks, and what the ports do not do, are listed in requests/we-acts-material.md item 11.
- OPEN (spec-acts:ACTS-1): the violence, motion, knowledge, things/exchange and talk families are not staged. Their engines read facts the world does not model (body sheets of both sides, the place geometry, door and key records, the beliefs of hearers), so their acts take the class-table path and record `world.acts.typed` (`dispatch/social.rs`). Play, art and faith are staged.
- OPEN (spec-acts:ACTS-1; matching request in requests/we-sim.md): nothing in a generated world gives a person a digging tool or seed, so the staged field work runs only with items supplied from outside, today only in tests, and the land store of a generated world stays empty. `land.plow` needs a plough, spade, hoe or stick (`dig_poor`) and has no row for bare hands; `sow` and `plant` need seed (an item named as a crop of `land_crops.json`) and a tilled plot; `weed` needs weeds, which grow only on a plot already in the store, `reap` needs a ripe crop, `thresh` needs sheaves. Weeding and threshing have a row for bare hands and a knife reaps (`reap_poor`), so a sickle, scythe or flail only makes that work faster. World items come from two places. we-sim `gear::materialize_items` makes only rows of `gear::CATALOG`, which has no field tool and no seed (a `hoe` counted in a person's stock is the gap `sim.gear.no_reference_mass` and becomes no item). `Effect::ItemMade` makes the products of acts, and no craft recipe or trade makes a digging tool; seed comes only from threshing and from reaping root crops, so from a crop that is already there. The `sickle` and `hoe` of the farmer and the ploughman in the household pack (we-society `premodern.json`) are names in `belongings`, which no code turns into stock or items. Wanted: catalogue rows with sourced masses, and a source that gives the things to people (stock, kit or recipe; seed too). Test wanted: a we-world test in which a person plows and sows with a tool and seed the world gave him, not ones the test made with `items.create`. It may move goldens.
- OPEN: act-made fires and scenes do not meet. A scene's `FireScene` does not show the fires of `ActsExt.elements`, and the hearths a scene derives are not in that store, so indoors an act that lacks a fire is not staged.
- OPEN: works of acts and scenes share `LinkWorldData.features`, but a scene begins a job anew instead of going on with an unfinished feature (we-links water.rs `timed`), gives nobody the cover of a shelter that stands there, and an act cannot draw from a finished ice hole (`water_near`). Finished features, an ice hole too, are never dropped.
- OPEN: a scene knows how much water is in a wet thing (`SceneItem.soak_kg` from `Item.soak`), but what `water.dry` of a scene dries stays in the scene's copy: no effect brings it to the record, so after the scene the thing is as wet as before.
  (The scene port `water.dry`: deleted 2026-12-29, never reached by a running world.)
- OPEN: the heat of a fire does not reach the body of who warms himself at it (`el.warm_self`); it is the gap `world.acts.element`.
- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 91; not built yet; the effort is charged to the body once, `ActsStore::met_over`): the energy an act costs does not reach the body, for any family. `ActEvent::EnergySpent` and `ActsStore::met_now` have no reader, and the body tick of a scene uses `met_min` only for the time it lags behind. What a staged act says it spent is the gap `world.acts.residue` (`body:need:kcal:spent`, `body:need:ml:spent`) and no meal or drink (tests `a_spent_need_is_a_gap_and_no_meal`, `plowing_is_no_meal`). When the charge is added for all families, the rows of the land acts must not be charged a second time.
- OPEN: the water in a vessel (`ActsExt.elements`) is no food of the food family. A drink from it, or a boiling that needs it, is not staged and is the gap `world.acts.typed` (test `the_water_in_a_vessel_is_a_gap_of_the_food_acts`).
- OPEN: `port_view` (`dispatch/elements.rs`) takes the roof and the water source of a place from the derived place graph.
- OPEN: the numeric notes of made things (`lot`, `grain_kg`) have no field in the item record; each is the gap `world.acts.residue` (test `the_notes_of_a_made_thing_are_gaps`).
- CHANGED: `SNAPSHOT_FORMAT` is 12 (land store, `ActsExt.elements`, `PortCall.actor` and `PortCall.place`, `Process.alone`). Older saves are refused by their format (tests/persist.rs `a_format_11_save_is_refused_by_its_format`). The fingerprint goldens moved with the number and by nothing else (with 11 every key has main's value); they are re-blessed, reasons in BLESS_LOG.md.
- MERGED main (2026-12-25, in 283626d): the DECISIONS entries of this chunk are 43 to 51. The land engine now gets the grip of the actor's species (test `land_acts_are_judged_by_the_grip_of_the_species`). A reopened world keeps the place graphs it was closed with (`Snapshot.places`), so the reopen tests of this chunk compare the graphs of both worlds.
- RESOLVED (requests/_external-review.md C1): `thing_facts` builds the props of things from the item record, and `Engine::advance_acts` advances the long acts through `ActsStore::advance_processes_of` (tests in tests/long_acts.rs). Persons and places named by roles get only the props of the state an act left on them (`role_entity`), none of their own.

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
    needed); otherwise the fix is a faster `assemble` (we-cosmos) and a faster year search: `first_home` in we-world, which calls `PlanetModel::with_life` and the society's home search for each candidate year.
  - OPEN: test time. `tests/determinism.rs` is dominated by `people_age_are_born_and_die_over_a_year`
    (8 seeds x 40 people x 400 days, already one thread per seed); it is simulation cost (item 10), and
    shrinking the seed set or window would weaken the birth/death checks. `[profile.test]` is already
    `opt-level = 1`; a higher level trades build time and memory (the build limits of wecargo) for test time,
    a workspace decision for the owner.

## Integration v3: goldens v3 (golden matrix, ARCHITECTURE 11.6)

- RESOLVED (merge a48d397; the far-skip part of goldens:G6, chunk r1-far-skip-rollup; test results in requests/we-sim.md,
  "Integration v3, chunk r1-far-skip-rollup"; still OPEN in G6: no aarch64 golden run): a far long skip (over
  `far_threshold_years`) used to run nothing of ARCHITECTURE 7.2 for its Statistical sites. They now settle one timeline
  year after the other (`we_sim::daily`, DECISIONS 60): polity and planetary tier, population, `Rollup` and
  `RolledUp` rows, which the +1000 y window of tests/golden_matrix.rs asks for.
  - Everybody of genesis dies in the 999 years. At the end of a far skip a new generation of the roster
    (`genesis::RosterEpoch`) fills the home settlement, after the local hazards up to the last yearly step
    (`Engine::hazards_to_cursor`) and the missed days of the last year are settled. Every window
    of the matrix asserts that somebody lives there. The save keeps the epoch: `SNAPSHOT_FORMAT` 14 -> 15.
  - MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 60 and 66; not built yet; the tier of a site follows the year): later generations take their jobs from the tech tier and size rank of the genesis year
    (`genesis::roster`). Needed: a tech tier of the site that follows the timeline.
  - The +1000 y window needs `sim.rollup`, `sim.rolled_up` and `hazard:cataclysm` events for both planet seeds, and
    `sim.war_declared` for seed 2 (249 in the first run). Seed 1 had none in that run, and the reason is its map, not
    the polity tier: the home country is one province and had no neighbour in any sampled year (every 40th of 400), and
    without a decision from outside `we_society::polity` starts wars only between neighbours. The wars of that planet are
    between other countries.
  - Tests through the public API: tests/residents.rs
    (`a_far_skip_leaves_living_newcomers_in_the_window_and_the_dead_stay_dead`,
    `the_window_after_a_far_skip_is_filled_around_the_survivors`,
    `newcomers_of_an_unwatched_settlement_wait_for_an_observer`) and tests/determinism.rs
    (`a_far_skip_of_the_same_world_ends_in_the_same_world`, `the_yearly_rows_of_a_far_skip_are_in_time_order`: it needs a war
    and a cataclysm of the home within 80 years, so it runs planet seed 2, whose home country is at war from year 26; with
    seed 1 it failed, for the reason above. A trial run with seed 2 passed).
  - RESOLVED (28 Dec 2026, fix/r11-links; not built yet; `Engine::change_lod` changes the level, `Engine::tell_lod` logs it after the catch-up): `Engine::retier` logs the `LodChanged` and `SiteLod` rows of a
    promotion at the instant of the return and after them the rows of the hazard catch-up up to the last yearly step
    (`hazards_to_cursor`) together with those of `settle_missed`, sorted by time, which carry the earlier instants of
    that step and of the missed days. So the log after a far skip is in time order for the yearly rows, not as a whole. Logging the missed
    days first would order a far skip; for `Engine::watch` on a Statistical site the log already stands at the present.
  - RESOLVED in the same merge: life:WB-12 and spec-world:WSPEC-06 (requests/we-sim.md, "Integration v3, chunk
    r1-far-skip-rollup").
  - Goldens: the keys that moved, each with its reason, are in the same section of requests/we-sim.md. Blessed 2026-12-26 (a reason per key in BLESS_LOG.md).
    One more reason for `.y1000`: the local hazards of the last year now fall on the survivors at the return, not on
    generation 1 at the next local midnight.
  - To time at the build: `MapPolity` reads one `Society::genesis_counts` (new method of the port, without names) per year, 999 in that window.
  - Also fixed in code: replay skipped `Detached` rows with `died: true`, so a controller that left after
    the death of its person came back when the save was reopened without a closing snapshot. Every `Detached` row is a
    replayed input now (test `a_controlled_death_in_a_far_skip_is_reported_once_and_replayed`).
  - Also fixed in code: `Engine::long_skip` refreshes the place graphs before its fold (test
    `a_fold_starts_with_the_homes_of_its_first_day`). A skip that folds can move if a home changed since the last
    standard midnight. The `.y1` windows fold only on a planet with a very short day (requests/we-sim.md, same section).
- OPEN (aarch64 only): ARCHITECTURE 11.6 asks the matrix to match on x86_64 and aarch64 and in debug and release.
  Debug == release is covered by the `default` and `release-goldens` stages of `scripts/check.sh`, which compare
  against the same json (checked by hand before; release-goldens passed through
  the script on 99de8ab, 2026-12-25, in 194 s, compilation included).
  There is no CI service, so the script has to be started. No aarch64 machine was available for the other match.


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
- MENDED IN CODE for holds, hiding, lies and signals (28 Dec 2026, fix/r11-links, DECISIONS 103; not built yet): the marks a contest leaves have no reader. `Marks::held_by`, `holding`, `hidden_from`, `forced_of` and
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
  `who_sleeps_from_exhaustion_is_not_asked_and_does_not_walk`; DECISIONS.md 35).
- OPEN: an observation away from a decision point still reads bodies at their last daily step (own needs and signs,
  and who is seen asleep): looking steps nothing.
- RESOLVED (not built): who leaves a scene takes his captivity with him at once (`we_links::society::leave`, test
  `a_leaver_takes_his_captivity_as_it_stands_with_him`), and the body tick leaves a bound captive sitting.
- RESOLVED (not built): `SNAPSHOT_FORMAT` is 7 (main: 4 names, 5 trace keys, 6 places of a home just lost). Older saves are refused by their
  format number on open (`LoadError::VersionMismatch`) and on rollback, with no migration, for two reasons:
  `SceneRun.busy` holds only the verb now (the time left is the process's own), and act checks and contests roll
  under `act_key`, so the rows after an older snapshot would be replayed with other dice. Tests
  `a_snapshot_of_the_old_act_state_is_refused_by_its_format`, `a_running_act_in_the_old_saved_form_is_refused`. The fingerprint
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
  `body.no_needs`) is never forwarded to `Engine::gap`, so these faults appear neither in
  `st.gaps` nor in the event log. The list also holds ordinary notes (`beast.wants_fight`, `hold.no_flee`,
  `society.order_unheard`, `approach.walk`), so first decide which codes are faults. Forward
  without emptying the list: tests read it back through `has_gap_for`.
- OPEN: work a trades act leaves to another class (chained step, delegated shift) is named in
  the gap `world.acts.residue` ("class:ref:step"), and an engine error in the gap `world.acts.unresolved`; no runner executes those steps yet.
- RESOLVED: the builder half of item 4 (listed as open in the round 3 status). `we_links::population::actor_of` is the
  only loader: `Engine::load_actor` calls it for the cast at the open and for a newcomer (`admit`). It loads wounds and
  languages too; gear and ties are added by `load_gear` and `load_ties`. Still OPEN in item 4: `SceneActor.literate` is
  not filled, and there is no fold-back of the scene body state into `we_body::Body` on close (requests/we-links.md: a direct one
  would apply wounds twice, since the wounds already go through `Scene.effects`).
- PARTLY: the pass 4 `SensesBodyView` row. `Engine::seat_sight` now also passes the functions of eyes, ears and head
  left by the wounds (`part_functions`; test `a_head_wound_lowers_the_sight_for_the_seating`). The view is still built
  in we-world; a `Body -> SensesBodyView` builder is still wanted.
- OPEN, the part of the species is done (28 Dec 2026, fix/r11-links, DECISIONS 101; not built yet: the percepts read the senses of the species) (w3 3.6.3): the senses of the body apply to the seating only. `Engine::seat_sight` keeps just
  `Senses.sight`; from moment 0 on the percepts of we-links use the constant `perception::SIGHT = 1.0` and
  `SceneActor.hearing_loss_db` of the body profile. A severity-4 head wound (eyes and ears 0.2) therefore seats a
  person nearer, but in the scene he sees and hears as if unhurt; age, alcohol and fatigue do not lower his sight
  there either. The gap `seat.wound` is also raised only for the cast at the open, not for an admitted person.
  Wanted: a sight factor and the wound hearing loss (-20*log10(ears)) on `SceneActor`, filled for the cast and for
  newcomers, refreshed when the body changes in the scene (body tick), read by `sight_of`, `sight_strength`, the
  gestures, speech and the chase, with a test on in-scene percepts. The profile's `hearing_db` must not be added on
  top of the age loss that `senses_of` already includes. Goldens will move.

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
- RESOLVED (branch fix/r1-effects-contract): `Versions.data` is `we_core::data::data_hash` over every embedded data file
  (`EMBEDDED_DATA` in crates/we-world/src/engine.rs), no longer a constant bumped by hand (ARCHITECTURE.md 10.1). Tests in
  src/engine.rs: `the_data_stamp_covers_every_data_file` (a changed text changes the stamp, and a data file outside the list
  fails the test) and `a_save_of_other_data_tables_is_refused` (`VersionMismatch`).

## Integration v3 round 1 (branch fix/r1-effects-contract)

- DONE, decided by the spec: s09 LIGHT_OF gives a room `Light::Window` and a workplace `Light::Indoor`, so `places.rs` takes the class
  from `we_space::graph::light_of`. Homes have `DF_WINDOW` (2 %) and workplaces `DF_INNER` (0.2 %), and acts, observation and scene
  share this through `lux_at`. Still OPEN: the factor of the actual building (w1 3.18.4 `daylight.of_build`, else `typical()` 0.01369)
  instead of the [unverified] constant `DF_WINDOW`.
- DONE: a long act that stops unfinished, by the re-check of `advance_acts` or by `interrupt_acts_of`, drops its attended work from
  the residue router (`Engine::settle_long_act`; test `a_staged_long_act_stopped_by_the_re_check_leaves_no_residue`).
- DONE: one outdoor light. The scene environment, the observation, the acts and `GodView::sky_at` all read the full
  sky model of `we_sky::light` (w1 3.27: sun, moons and stars under cloud and fog; `Engine::outdoor_lux`, `we_sim::sky::lux_at`). The
  sun-only formula of we-sim and `SkySample.lux_sky` are gone; `WeatherSample` carries `fog`.
- DONE: the held residue of a long act that lands between two moments reaches the open scenes (`Engine::with_open_gear`; test
  `a_loaf_eaten_by_a_staged_long_act_leaves_the_scene`).
- DONE: a held food state lands as the change the act was planned to make, on the food as it is by then (`Engine::land_food`,
  `ActsExt.planned_from`), so food spoiled, cooked or cut in between stays so. Tests in dispatch/residue.rs:
  `food_spoiled_while_it_chills_stays_spoiled`, `food_cooked_while_it_chills_stays_cooked`,
  `a_later_food_state_of_an_act_follows_its_first`, `a_food_change_is_rebased_on_the_food_of_now`.
- DONE: a thing a role names is in reach only where it is (`Engine::item_reach`; DECISIONS 28), at the start of an act and in its
  re-checks. In a scene the scene's copy of the thing decides who has it. Tests: `a_thing_is_in_reach_only_at_the_actors_place`,
  `a_cloak_carried_out_while_dressing_stays_with_the_taker`, `a_thing_is_in_reach_where_the_scene_has_it`.
- DONE: a free act outside the scenes, and the acts, link effects and end of one scene, bring the things of every other open scene
  in step (`Engine::with_open_gear`; DECISIONS 28). Tests: `a_thing_an_outsider_carried_off_is_out_of_reach_of_the_scene`,
  `a_thing_laid_down_elsewhere_does_not_come_back_with_its_bearer`,
  `a_thing_laid_down_in_another_scene_does_not_come_back_with_its_bearer`,
  `a_long_act_broken_off_by_the_end_of_its_scene_reaches_the_other_scenes`.
- DONE: `fetch` (move_self > grasp) takes a thing at another place: its reach is taken from the place an earlier `move_self` of the
  same plan leads to (`Engine::reach_along`), for acts outside scenes. In a running scene a `fetch` from another place is refused
  (`exit.by_leave`, DECISIONS 54), so the re-checks of a long act look from the place of the scene. Tests:
  `fetch_takes_the_thing_at_the_place_it_goes_to`, `a_long_fetch_stops_once_the_thing_is_carried_off`,
  `the_way_out_of_a_scene_starts_at_the_place_of_the_scene`.
- DONE: while a scene is open, acts and the gear of a cast member follow the scene's copy of a thing its links moved
  (`Engine::moved_copy`, `Engine::own_facts`, `Engine::load_gear`; DECISIONS 28): the one the record still names cannot use it or lay
  it down, unless who has it now is within arm's reach (s11 3.3), and does not bring it into a second scene or back into the first. Tests:
  `one_who_lost_a_thing_in_a_scene_cannot_lay_it_down`, `one_who_lost_a_thing_lays_it_down_out_of_a_hand_in_reach`, `one_who_lost_a_thing_in_a_scene_does_not_bring_it_along`.
- DONE: a thing dropped or wrested in a scene and taken back by the one its record still names is his again in the scene
  (`Engine::moves_of`, `Engine::note_moves`, `Engine::refresh_gear`; DECISIONS 28). Tests:
  `a_thing_lost_in_a_scene_and_taken_back_is_in_the_hand_there`,
  `a_thing_dropped_in_a_scene_and_picked_up_from_outside_leaves_the_scene`.
- OPEN: the record itself is not updated. we-links `apply_drop` (touch.rs) and `mirror_gear` (fight.rs) move things only in the scene
  copy and give no `Effect::ItemMoved`, so `settle_late`, the held list of the observation (observe.rs) and everything after the scene
  closes still place a dropped or wrested thing with its old holder. The same gap exists in `port_act` pick_up and give (items.rs) and
  in `CaptiveDisarm` (society.rs). Note for the fix: link effects are applied only after the moment resolves, so a queued `ItemMoved`
  can overwrite a free act of the same moment on that thing. The record should be written from the scene's final holder.
- OPEN: a named tool (`Need::Tool`) is not checked for reach by the judge, so a knife lying elsewhere still serves when it is named.
- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 91; not built yet; scaled by the share left): a held mass (`MatEffect::Num` "mass_kg": drying, baking, frying) is still the mass planned at the start of the act, so what
  others took of the thing meanwhile comes back when it lands.
- DECIDED AND MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 91; not built yet; use and product are scaled by the share left, countable goods are made whole or not at all): a held residue (`dispatch/residue.rs`, `rows_left`) and a late contract (`we_sim::effects::settle_late`) check
  only that a used-up thing still exists, not that enough of it is left. When another person took part of it meanwhile, the act takes
  the rest and still gives its full food or product. Decide whether the food and product are scaled by the share left or left out with
  a `world.acts.late` gap.
- OPEN: the acts menu is not connected to the world. `we_acts::offer` / `offer_default` (s11 3.13, 8.8) have no caller outside the
  we-acts tests; the daily menu of an observation (`observe.rs`) is built from `we_sim::action::menu` and the `go` rows. So
  `undress`, `detach`, `extinguish`, `dry` and the other offers of props.tsv never appear as menu rows, and a controller can do them
  only by naming the class in a free frame. Wanted: in the daily branch of the observation builder, call `we_acts::offer` with
  `Engine::own_facts` (the facts an act is judged by, without the things dropped or wrested in an open scene; it is private to the
  dispatch module, so `observe.rs` needs it made `pub(crate)`) and the catalogue of `Engine.acts`, and turn each `OfferRow::frame()`
  into a draft that runs through the family dispatcher (`MenuKind::Free` carries a frame, but today only for a scene moment).
  `own_facts` lists only the things on the person, so
  things within reach and other people must be added for their rows. This changes menus and NPC choices, so goldens will move. Needs a
  we-world test: a person wearing a wet cloak sees `undress` and `dry` in the menu, and choosing a row does the act.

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
- DONE (merge of main, 2026-12-25, not built yet): this branch had `SNAPSHOT_FORMAT` 4 and DECISIONS entry 29, both
  taken on main. Its layout is now format 6 (main: 4 names, 5 trace keys) and its entry is DECISIONS 29. The refusal of
  another format existed twice; main's code stays (`SnapshotError`, `Snapshot::decode`, `SnapshotRefusal`,
  `decode_for`, `snapshot_format` in we-cli store.rs), ours is gone and its tests run on main's API. `Snapshot.places` and
  `Engine::load_snapshot` without a refresh are ours. we-sim `SAVE_FORMAT` went 2 -> 3 (`Site.t_cold_c`,
  `Displaced.home`). For later merges: git does not always report a conflict when two branches take one number; the
  command that lists who claims which is in requests/we-sim.md, "Integration v3, chunk r1-hazards-places: goldens".
- OPEN, owner: NPCs flee from a fear of 60, but the first fear state shown (Shaken) starts at 70 (DECISIONS 29).
- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 29 and 65 as amended; not built yet; he is interrupted at the minute of the hazard): the fear of the daily hazard pass does not interrupt a controlled person who is busy outside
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

## Integration v3 round 1 status (2026-12-21, chunk r1-fight-ports)

- RESOLVED: the gaps the links note in a scene (`Scene.diag`, fight gaps such as `fight.morale.save` included) go to the world gap
  ledger, and to the log as `core.gap` the first time: after the scene start, at the end of every moment and at the close
  (`Engine::log_link_gaps`; tests `a_refused_fear_save_reaches_the_world_and_outlives_the_scene` and
  `a_gap_noted_after_the_last_moment_is_told_at_the_close`; a refused start: `a_refused_start_still_tells_its_gaps`). Fingerprints of worlds with scenes move.
- RESOLVED: a save point of another snapshot format is refused as a version mismatch before the record is rewound
  (`RollbackError::VersionMismatch`; test `a_save_point_of_another_snapshot_format_is_not_restored`).
- RESOLVED: a body whose cursor is behind the scene is brought up to it before the scene touches it (`Engine::catch_up` at the open,
  `catch_up_newcomer` at an admission, `cast_to_moment` before a due moment that starts later), in the dwelling's air as in the daily tick;
  before a due moment a body already in the water of a water scene spends the time in it. The
  wounds and faints of a moment run for that moment only. Tests `what_a_moment_does_to_a_body_hours_behind_runs_for_that_moment_only`,
  `the_time_before_a_water_scene_is_not_spent_in_its_water`, `the_cast_of_a_scene_that_starts_later_is_brought_up_to_its_first_moment`,
  `a_body_that_dies_before_the_scene_is_a_recorded_death`. Fingerprints of worlds with scenes opened after the day boundary move.
- DROPPED at the merge with main: the input row `AdmitRequested`. A refused admission now changes nothing (`Engine::admit`), so there is
  nothing to replay (tests `one_who_dies_on_the_way_in_is_not_admitted_and_nothing_changes`, `a_visitor_who_dies_on_the_way_in_does_not_enter`).
- OPEN: a body that is in the water of a water place when a scene opens there lives the hours since its last daily step in the dwelling, as in
  the daily tick, and is out of the water then. Only the time between the open and a later first moment is spent in the water.
- OPEN: the log names one cause in two ways. A death in the daily body step is `bloodloss` (`we_sim::daily::live_until`), one in a scene is
  `blood_loss` (the code of `we_body::DeathCause`).

## Integration v3 round 1 status (2026-12-24, chunk r1-species-profile)

- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 97; not built yet; the gap `world.genesis.species_body` is gone) (new; DECISIONS.md 41, requests/we-cosmos.md "follows from item 3"): the people of a non-human species are created by
  the human person model. `Roster::draw` picks Female or Male evenly and builds two-sex human households, and
  `PersonInit` carries only the species id. Only the genesis head gets a sex of its own species
  (`genesis::genesis_sex`). The gap `world.genesis.species_body` records it.
- DONE: the builder half of item 4 - `Engine::load_actor` seats the cast and admits later arrivals through
  `we_links::population::actor_of`, and passes on the gap of a species the biosphere does not list. OPEN: folding the scene body state back into
  `we_body::Body` at close.

## Integration v3 round 1 status (2026-12-25, chunk r1-society-port-planet)

Merged into main in 9328eef (2026-12-26). The test result is in requests/we-society.md, same chunk.

- RESOLVED: item 3 - `genesis::MapPolity` reads army, guard, law, land law, conscription, food, wars and allies from the
  polity simulator (requests/_external-review.md C2), now through the port, `Society::genesis_polity` (DECISIONS.md 52).
  The older status lines above that list item 3 as open are out of date. Test: tests/genesis_full.rs
  `polity_facts_come_from_the_polity_simulator`.
- RESOLVED: the society now reads the real planet columns, so the homes of the planet worlds move. Besides the
  fingerprints (list in DECISIONS.md 52), the event kinds that tests/golden_matrix.rs requires in the windows of
  `planet_s1_p8`, `planet_s2_p8` and `planet_s12_p8` (for example `hazard:place_damaged`) depend on where the home lies.
  If one is missing, find out why before the list is changed. The first run (2026-12-26) found one missing:
  `hazard:place_burning` in `planet_s4_p8.y1`. The home of seed 4 had moved from 43.93/12.89 to -25.71/-16.77, where a flood
  drowns all 8 residents on day 29.5, and a wildfire lights only a lived-in home. The need stays and the scenario is
  now seed 12 (`planet_s12_p8`). With the relatives rule of the next item every window of seeds 1, 2 and 12 meets its
  needs, and the goldens are re-blessed with `SNAPSHOT_FORMAT` 13 (reasons in BLESS_LOG.md). Since chunk r2-world the
  scenario is seed 15 (`planet_s15_p8`), because fires are rarer (DECISIONS.md 65).
- RESOLVED (merge 9328eef): a relative who lives away from the genesis home was placed without the livability test
  the home itself has to pass, and died of heatstroke on day 3 (seed 42, tests/determinism.rs
  `the_world_lives_people_eat_work_sleep_talk_and_the_weather_changes`). The test now holds for his settlement too
  (DECISIONS.md 52). Test: we-society `engine::tests::relatives_live_only_where_the_caller_lets_people_live`.
- MENDED IN CODE (28 Dec 2026, fix/r11-links; not built yet; a relative goes to the neighbouring town where people live longest, or to the home itself, never to a worse place): in a world with `harsh_home` (no tried settlement passed, for example seed 43 with 24 persons on this branch) the
  relatives are not tested either, so they can still die of the weather there; the gap `world.genesis.harsh_home` says so.

## Integration v3 round 1 status (2026-12-25, chunk r1-fight-records)

- OPEN (spec w3 3.4, found while closing REQ-FIGHT-2): beast admission is missing, so no beast can be in a scene or a fight of the running world.
  w3 3.4 wants, in FIGHT_KINDS (Fight, Water, Chase), each living creature of the site inside the arena bounds admitted, sorted by id, with the
  mass of its fauna species (missing mass: gap `body.beast: no species mass`, and the beast is skipped). Today `Engine::open_scene` refuses any
  cast that is not a person ("only persons can be cast"), `Engine::admit` takes a `PersonId`, `we_links::creatures::individual` has no production
  caller, and `WorldState.creatures` has no production source (only a we-sim test inserts into it). `we_sim::state::Creature` also has no position,
  which the arena-bounds test needs. Until this is done the beast fields of `CombatantInfo` (`hungry`, `eats`, `species_card`; DECISIONS.md 42,
  requests/we-fight.md item 2) hold a value only in tests. Test wanted: a world with a living hungry predator of the site inside the arena; a Fight
  scene opened there has it among its actors, with `hungry`, `eats` and `species_card` filled in the fight info.

## r1-body-wiring status (2026-12-25)

Merged into main in 8161df5 (2026-12-26). The test result is in requests/we-body.md, same chunk. What is marked OPEN below
stays open.

- DONE: `pending_seconds` uses `Body::timing_view` on the scene's ground and light instead of its own
  `TimingView` on flat dry ground (Pass 4 item); `outside_point` takes the site's slope.
- FIXED: `surround::outside_point` wrote `EnvPoint.humidity` in percent (0..100), but the contract field
  is a share 0..1 (`EnvPoint::errors` checks `opt_share`) and every reader takes a share: `EnvPoint::body_env`
  (`BodyEnv.rh`; every scene body stood in saturated air), we-links fire/acts.rs (`fine_moisture_pct`) and water.rs
  (drying). Test `surround::tests::the_humidity_of_a_point_is_a_share`. Goldens moved (requests/we-sim.md, "Goldens this branch moved").
  w3 3.6.1 now reads `rh: env.humidity?` with a note that the Python value was in percent; this is a unit note, not a
  DECISIONS.md deviation. `SNAPSHOT_FORMAT` is 14: saves of format 13 and older
  hold percent (test `a_save_with_humidity_in_percent_is_refused`). 15 is the roster epoch of a far
  skip, 16 the place keys and the hazard step on the site place graph (DECISIONS.md 61, 63; test
  `a_snapshot_from_before_the_place_keys_is_a_version_mismatch`).
- FIXED: `outside_point` takes the footing of `we_sim::sky::OutsideGround` (the s09 3.16 `ground_at`
  verdict, so any lying snow is Poor; the 1 mm threshold `SNOW_POOR_MM` is gone) and makes it poor on a slope a walker
  slips on (test `the_footing_of_a_point_is_the_one_of_ground_at`). Scene goldens may move.
- DONE: `outside_point` takes `we_sim::sky::OutsideGround` (s09 3.16 `ground_at` over `MOIST_H` hours; no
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
- DONE: the open and `admit` build every scene person with `we_links::population::actor_of`; a newcomer
  now also brings his sleep, pain, needs and occupation. Scene goldens with an admission may move.
- DONE at the merge of main: the land and elements acts read the same ground (`Engine::act_outside`), with
  mud only from `sim.mud_rain_mm` on; an act on open earth in undecided rain or snow records the gap (test
  `an_act_on_open_earth_records_the_undecided_mud`). A `go` is logged with the effort of the walker's own pace
  (`Engine::go_pace`), no longer at a fixed one.
- FIXED: food counts as sunlit only without any precipitation (test
  `a_place_under_falling_snow_is_not_sunlit`); `place.rain` is the rain part alone.
- DONE: `Engine::load_speeds` sets `SceneActor.walk_ms`, `run_ms` and `swim_ms` of every person from the
  body, carried gear, ground and light of the scene and the scene posture, at the open, at admit and before the inputs
  of every moment; the constants 1.4 / 4.0 / 0.8 m/s of `SceneActor::person` no longer reach a world scene.
  `pending_seconds` counts the carried gear (`gear_kg`). An indoor scene without an env point has a level dry floor and
  unknown light (`body_env_in`). Tests: `an_approach_covers_the_metres_of_this_body_on_this_ground`,
  `the_speeds_of_the_cast_are_read_at_the_open_and_before_every_moment`,
  `carried_gear_slows_a_timed_step_but_not_hand_work`, `a_room_without_a_point_keeps_its_own_floor_and_light`.
- Goldens of this branch: requests/we-sim.md, "Goldens this branch moved" (blessed 2026-12-26, a reason per key in BLESS_LOG.md).
- OPEN: an indoor scene without an env point still gets the outdoor wind in the body tick.
- FIXED: `MenuKind::Go` / `Leave` in the daily mode refuse a person whose body does not carry him
  (`Engine::go_road`: `Feel::Refused`, `body.posture`, 1 minute, not moved; test
  `control::walk_tests::who_cannot_walk_does_not_go`). An offered exit without a known road is refused without a body reason,
  costs the minute and is the gap `world.go.road` (test `a_road_nobody_knows_is_refused_and_told`); the way starts at the
  place whose exits the menu offers (test `somebody_off_the_graph_walks_from_the_street`). A walk over open ground records
  undecided mud and snow (`Engine::go_ground_gaps`, test `a_walk_records_the_undecided_mud_and_snow`). A free act that
  carries him to another place follows the same road (test `a_free_act_to_another_place_takes_the_minutes_of_the_way`).
  A refused free act tells why (`FreeRun.refusal`, passed into `OutcomeView.refusal`): `body.posture` for a way his body
  cannot walk, otherwise the reason of the act pipeline (test `who_cannot_walk_is_told_so_by_a_free_act`). In a running
  scene a free act that leads out is refused with the cause `exit.by_leave` (tests
  `a_free_act_does_not_carry_an_actor_out_of_his_scene`, `the_way_out_of_a_scene_starts_at_the_place_of_the_scene`,
  `a_refused_free_act_tells_its_cause_and_its_reason`). A free act
  that moved him records undecided mud and snow (test `a_free_act_to_another_place_records_the_undecided_mud_and_snow`).
  No golden moved through a refused free act.
  In a scene he stays too, with the failed move `exit.cannot_walk`: `Engine::cannot_walk` reads the body and not
  `walk_ms`, and before the links resolve, so he keeps his position and does not count at the door (tests
  `who_cannot_walk_does_not_leave_the_scene`, `who_cannot_swim_leaves_deep_water_and_who_cannot_walk_does_not`,
  `who_cannot_walk_does_not_hold_the_door_against_a_healthy_leaver`). Who is held at the exit is told so (test
  `who_is_held_at_the_exit_stays_and_is_told`). DECISIONS.md 54.
- DONE: a scene without an env point reads the ground outside once per step of a moment for its whole
  cast: once for the speeds (`load_speeds`), once for the resolve order (`moment_order`, only when a decided act is timed or
  something is said) and once for the body tick; a scene with its own point does not read it in these steps (test
  `a_moment_reads_the_ground_outside_once_for_the_cast`).
- FIXED: the trace of rain in a snowfall is not heard as rain (`ambient` uses `wetting_rain`; test
  `rain_starts_with_a_sound_and_snow_does_not`).
- DONE: `load_speeds` also stores the mover of the body (`SceneActor.mover`), and the fight moves by it, so
  spent effort, old wounds and a tourniquet count there too (test `the_fight_moves_at_the_speeds_of_the_body`).
- OPEN: a done free act reaches the links under its full class id (`violence.flee`, `motion.run`,
  `violence.surrender`), but we-links space.rs and society.rs read the bare verbs `flee` / `run` / `surrender`. So a
  valid free flight moves nobody and a valid free surrender makes no Captive event. Wanted: translate the class where
  scene.rs records the free act (violence.flee -> flee, not the delegate verb run), with a test in a Chase scene. Check
  first that the attempt comes back done in a scene.
- FIXED: a refused free act no longer reaches the links as a verb, so a refused `flee` moves nobody (test
  `a_refused_free_flight_moves_nobody`). Scene goldens with a refused free act may move.
- DONE: a rollback to a save point of another snapshot format is `RollbackError::VersionMismatch`, in the CLI
  exit 3 and code `version_mismatch` (tests `a_save_with_humidity_in_percent_is_refused`,
  `rollback_errors_keep_version_and_verification_apart`).
- OPEN: `surround::under_water` keeps its own copy of the deeper-than-the-ankle rule of `ground_at`; sharing it needs the
  body height in `inside_point`.
- FIXED: the gap `world.observe.lux` (a decision in a light nobody knows) belongs to the applied decision
  (`Engine::note_unknown_light` from `apply_intent`, `wait_inner` and `defer_inner`), no longer to the look, which is not in
  the log. A wait or a deferral after a look replays to the same gaps (tests in `observe::view_tests`:
  `an_intent_in_unknown_light_records_the_gap_and_replays_it`, `a_wait_in_unknown_light_records_the_gap_and_replays_it`,
  `a_deferral_in_unknown_light_records_the_gap_and_replays_it`, `a_look_before_a_decision_leaves_nothing_in_the_world`).

## r1-space-place-graph status (2026-12-25)

- RESOLVED (merge 0b40d43): item 5 (REQ-WORLD-5) - the site graph stays owned by we-world and reaches we-sim through `GraphRoads` and
  `WorldOracles::place_graph`; `Address` is the one of we-contracts (DECISIONS.md 61), and `we_sim::homes::Address` named in
  item 5 no longer exists. A workplace has the kind and light of the `workplace` of its occupation (`places::work_kind`,
  DECISIONS.md 63).
- OPEN: farmers have their own Field `work.farmer` beside the site place `field`; outdoor workplaces keep the 40 m link of the
  workshops; occupations with the workplace Home (weaver, healer, midwife) still get a separate building.
- RESOLVED (merge 0b40d43): `pending_seconds` takes its seconds from `we_links::timing::PersonTiming` and no longer builds the
  `TimingView` itself (DECISIONS.md 64).
- OPEN, we-contracts / we-society: `HomeSetup.address` is free text built from the street name (we-society engine.rs), while
  the homes of the world have a typed `Address` from `we_sim::homes`. The two do not name the same dwelling. Wanted: an
  `Address` in `HomeSetup`, used by `homes::plan` for the head; it moves goldens.
- OPEN: nothing in production stages `Staged::Things` or `Staged::Violence` with `timing` from
  `we_links::timing::WorldTiming` (requests/we-acts-social.md, r1-space-place-graph).
- OPEN (requests/we-space.md 7; DECISIONS.md 62): the act facts do not ask `Body::hold_limits`. `act_facts_without` (dispatch.rs)
  leaves `act.body.lift_kg` at None, so `Need::Lift` of `grasp` and `carry` (we-acts judge.rs) passes for any mass. `craft_typed`
  (dispatch/typed.rs) and the `load_ok` of `el.carry_water` (dispatch/elements_typed.rs) therefore always take their fallback,
  the 40 kg of `CraftActor::human` times `caps.strength`. Wanted: `lift_kg` filled from `Body::hold_limits`, both fallbacks
  deleted, and a we-world test in which the grasp of a too heavy thing is refused with `BodyWeak`. `lift_kg` is one number: it does
  not cover the load already held, and `carry` checks a thing that is in the hands already, so do not take it from the free
  hands alone. Who stages `Staged::Things` must fill `XFacts.hold` from the same limits for everybody who may take a
  thing; without a row `XFacts::can_hold` (we-acts-social things.rs) takes 25 kg. May move goldens.
- OPEN, owner: the places of the site graph have no display name, so a bare occupation ("smith") is no label of a workplace;
  its key "work.smith" is.

## Integration v3 round 2, polity and genesis (merge 12f998f; DECISIONS.md 67)

- RESOLVED (society-port-planet#50, #51, #53): the colleague and the boss of the head have the head's workplace, also with another trade, and a
  workplace of the site graph stands while somebody has a job there. This changes "one workplace per occupation" of item 5. Tests:
  `genesis::tests::the_colleague_and_the_boss_work_in_the_heads_building`, tests/genesis_full.rs `known_people_of_the_home_keep_their_occupations`.
- RESOLVED (society-port-planet#0): every settlement has a reference income in the money of its country, from the home income. Test:
  `genesis::tests::settlements_pay_on_the_scale_of_their_country`.
- RESOLVED (society-port-planet#2, #16, far-skip-rollup#15): `MapPolity` keeps every `SocietyFault` and gives it to the gap. Test:
  `genesis::tests::a_fault_of_the_society_is_named_by_the_polity_gap`.
- Goldens that move: all of matrix.json, genesis.json and the snapshot keys of scenes.json (`SNAPSHOT_FORMAT` 17); the planet worlds also by the
  guards, the reference incomes away from home and the workplaces of the colleague and the boss.

## Integration v3 round 2, acts (merge 12f998f; DECISIONS.md 68)

- RESOLVED (act-facts-fields#57): a free act is felt by the degree of its roll (`FreeRun.feel`). A failed try was shown as `refused` and logged as
  a failed move `act.refused`; now only an act that was not tried is. The scene log counts a try that came to nothing as not done. Tests:
  `a_free_act_is_felt_by_its_degree`, `the_view_tells_a_failed_free_act_from_a_refused_one`, `a_failed_free_act_in_a_scene_is_not_refused`.
- RESOLVED (hazards-places#4): who dies, faints or falls asleep in the moment he chose to leave stays in the scene, a living one with the failed
  move `exit.senseless`. Tests: `who_faints_in_the_moment_of_leaving_stays`, we-links `who_faints_before_he_gets_away_stays`,
  `who_did_not_get_out_after_all_is_back_on_the_arena`. The body of who leaves the arena lives that moment too
  (`Engine::body_tick`; test `who_runs_off_the_arena_lives_that_moment_and_no_later_one`). The result `stopped` of who was killed while leaving is told too (hazards-places#11 of
  _r2_left_for_later.json).
- RESOLVED (family-state-world#88): the row `ActsDay` after a long skip names the day the acts were done on, the one the skip began on, and
  not the last day of the skip. Test: `a_long_skip_closes_the_acts_of_the_day_it_began_on`.
- RESOLVED (far-skip-rollup#36): `attach` settles the missed days of a dormant site before the person is the controller's, so he talks and is
  talked to in them. Test: tests/skip_live.rs `who_is_taken_after_a_far_skip_has_lived_the_missed_days`.
- OPEN: nobody perceives a faint in the doorway in the moment it happens. `tell_body_events` and `seen_outcomes` (scene.rs) use the
  percepts taken after the links took the leaver off the arena, so his `BodyEvent` has an empty `seen_by` and the others
  see him lying there only from the next moment on.
- OPEN: a fighter who goes through the door by the fight move `flee` (or over the edge) and faints or falls asleep in the body tick of
  the same moment stays off the arena. `resolve_moment` calls `space::exit_undo` only for the chosen leavers (`leaving`,
  DECISIONS.md 68). As the last of his side he then counts as removed by force (`won`), not as fled.
- Of these only the body step of who leaves the arena can move a golden key: one whose window has a scene somebody leaves or
  flees. The same holds for a live fight whose last fighter of a side goes off the arena: it now ends in that moment, not one later
  (DECISIONS.md 69). Checked in the build step at 3f71f08: matrix.json and genesis.json stay, `fight_seed12` of scenes.json moves. That
  fight ends after the same 24 moments, but as `fled` (before: `side_stopped`, the fighter off the arena was not counted as fled), and the
  pursuit opens. With `space::flee_the_fight` switched off the old value comes back.
- `scene_goldens` (tests/stage_env.rs) follows that: it asks for the end `fled` and for the pursuit with both fighters, and pins the world when
  the pursuit waits for its first decision. `fight_scene_events` counts the rows of the fight scene only. `fight_seed12` is blessed with its reason in BLESS_LOG.md.
