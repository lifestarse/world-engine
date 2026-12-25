# Requests from we-sim (wave 4)

Pass 3 status: items 3 (muster rules: `levy_rule`, `draft_eligible`, `muster_size`, `enlist` now come from `we_society::muster`), 4 (`polity::settle_engagement` runs `we_society::engagement::{tally, war_delta, side_country}`), 6 (`PatchGround::from_refined` / `of_planet`, `PatchGround::eco_of`, `planet_land_means`, `daily::open_patch`), 14 (`gear::materialize_items`: carried catalogue gear is real `ItemRegistry` items, synced daily from the counters) and 15 (`events::to_event` / `emit_all`: `SimEvent` is an `EventPayload` of kind `sim.event`, gaps become `core.gap`) are resolved inside we-sim. Item 13 is partly resolved: ItemState, ItemMoved, ItemMade, Transit, Posture, Aid, PlaceState and Trace are now applied by `apply_effects` (preconditions checked before any write) and reported as `SimEvent::Applied`. Door, Grab, Hidden, Lie, Signal, Text, Process and Forced are still routed.

## New in pass 3
21. we-hazards: `CataclysmWorld::exposure` reports only nodes with a death share; non-lethal nodes (ash fall, crop failure without deaths) reaching a site are invisible to the daily step. A per-point "nodes acting in [t0, t1]" query would let we-sim report every onset.
22. we-checks / we-body: `Body::aid` takes `we_checks::WoundId` while `Effect::Aid` carries `we_contracts::keys::WoundId`; we-sim converts by the raw u64. One shared id type would remove the conversion.
23. we-space: gear items are derived from the `econ.stock` counters; an `ItemMoved` that takes a gear item off its person is undone at the next daily sync because the counter still counts it. Wanted: a rule for which side is the truth (or a counter change emitted with every item move).

Pass 2 status: items 1 (qualify/sentence now call `we_society::law::qualify` + `CulturePack::default_pack()`), 2 (`we_sim::society::PolityTimeline` records `PolityWorld` state cards per year and implements `PolityOracle`), 5 (`we_sim::weather::EngineWeather` implements `WeatherOracle` over `PlanetModel.weather`), 10 (`we_sim::kin::kin_bases`) and 17 (indexmap dropped from the we-sim manifest) are resolved inside we-sim. The rest stand.

## New in pass 2
18. we-society: `StateCard` has no guard strength; we-sim derives guards as 5% of the army per province (`society::GUARD_SHARE_OF_ARMY`, unverified). A real per-settlement guard figure is wanted.
19. we-society: `PolityWorld` answers only its current year; a read-only `state_card_at(id, year)` over history would let `PolityTimeline` avoid advancing a world copy.
20. we-hazards: `daily` steps house fires itself; we-sim passes no hearths because its own household fires are rolled per address in `wide`. A flag to disable the internal house-fire roll would make this explicit.

## Pass 4
Resolved inside we-sim: item 3 (`guests::muster_cards` / `materialize_recruit` call `we_society::muster::muster`),
item 11 (burn and frost wounds are added as body wounds of that kind, grade = severity) and the rest of item 13
(Door, Grab, Hidden, Lie, Signal, Text, Forced and Process go to the `marks` store in `WorldState`; an interrupt of an
acts-store process is forwarded to `ActsStore::interrupt`).
24. we-contracts: there is no effect that sets `Item.hidden`; the local `hide_item` handler only puts the item down.
    An `Effect::ItemHidden { item, hidden }` (owner Space) would close this.
25. we-hazards: the per-point "nodes acting in [t0, t1]" query is still wanted. we-sim now samples
    `CataclysmWorld::hazard` at the start, middle and end of each local day for non-lethal onsets, so a node shorter
    than half a day that cannot kill can still be missed.
26. we-hazards: a per-site food-deficit figure (like `Shock::food_deficit`, but at a point) would replace the local
    grain factor `1 + 2 * (1 - exp(-level))` (`hazards::cataclysm_grain_factor`, unverified).
27. we-space: `DoorState` overlays live in `WorldState.marks.doors` because WorldState holds no `PlaceGraph`; the
    scene layer should read them back (or WorldState should own the site graphs).

Each item has a local workaround in we-sim; none blocks the build.

## we-society
1. Law bridge. we-sim keeps an interim rule table in `law.rs` (qualify / sentence_for / consequences) and its own
   `SocietyStore` (captives, raw cases, cases, drafted, musters, war tallies). Wanted: a small pure API
   `qualify(offence, context) -> charge` and `sentence(charge, polity law) -> Sentence` from `we_society::law`, so the
   table can be dropped.
2. Polity facts per year. we-sim reads wars, allies, conscription and guard strength through its own
   `PolityOracle` trait (`oracles.rs`). Wanted: an adapter from `we_society::polity::PolityState` / history to
   `PolityFacts { polity, population, army, wars, allies, conscription, guard }` (or the trait implemented upstream).
3. Muster cards. `guests::materialize(GuestSource::Muster, ..)` takes a ready `MusterCard`; the roster generator
   (`we_society::muster`) is not called from we-sim.
4. Sides / engagement. `polity::sides_for`, `stance`, `apply_engagement` are local; they should become thin calls
   into `we_society::sides` / `engagement`.

## we-cosmos / we-world
5. `WeatherOracle` adapter: `at(lat, lon, Instant) -> Option<WeatherSample { air_c, rh, wind_m_s, cloud, precip_mm_h }>`
   over `PlanetModel.weather`. Without it the daily body tick reports the gap `sim.daily.no_weather` and household
   fires report `sim.wide.no_weather_or_sky` (no guessed weather).
6. Conversion `we_environ` ground / `planet.refine("street", 41)` -> `we_sim::patch::PatchGround` (41 x 41 tiles and
   biomes, mean temperature, day length, longitude) and the `Eco` richness inputs (planet and local precipitation and
   temperature).

## we-perception
7. Patch perception uses an interim local rule (`patch::PatchRun::sense`): light- and size-based sight range, point
   source hearing with 45 dB wall loss, 25 m vibration. Wanted: a compact `senses_of` + `perceive(observer, sources,
   barriers, light)` entry point that takes plain positions so the patch can call the real senses core (s10 4.7).

## we-mind
8. `AgentView.last` is filled by the queue from the live plan; a `DailyWorld::view` that reads its own stored plan
   breaks step-size independence (found by test). Worth a doc line on the trait.
9. Calibration: the household `drink` verb gives 250 ml and `eat` gives no water, so an NPC that lives only by its
   own verbs dies of thirst in we-body within days. we-sim supplies the shortfall to the body's water norm at the
   daily tick (marked NEW in `daily.rs`). Wanted: either meal water in `NeedGain`, or a thirst signal in `AgentView`
   taken from the body (`reserves.water_def_ml`) instead of minutes since the last drink.
10. Ties bases: we-sim passes `NoBases` everywhere; kinship bases (parents, household) should come from a
    `TieBases` implementation over `Person.core.relation / head / origin`.

## we-body
11. `Effect::Wound` of kind burn / frost has no `add_check_wound` row; we-sim routes those as `SimEvent::Routed`.
12. A public "daily intake still owed" helper would replace we-sim reading `needs.reserves` fields directly.

## we-space / we-acts (routing)
13. Effects owned by stores whose mutation API we-sim does not call (ItemState, ItemMoved, ItemMade, Door, Grab,
    Hidden, Lie, Signal, Text, Trace, Process, PlaceState, Posture, Transit, Aid, Forced) are emitted as
    `SimEvent::Routed { owner, effect }` for we-links to apply. Wanted: `ItemRegistry::apply(&Effect)` and
    `ActsStore::apply(&Effect)` style entry points so `apply_effects` can be the single router for them too.
14. Gear is a per-person carried view (`Person.ext.gear`, from the household stock) rather than `ItemRegistry` items.

## we-contracts / we-core
15. `SimEvent` is a we-sim enum; mapping to the shared `EventPayload` / event log sequence numbers is left to
    we-world (`Outcome.seq` stays None, `Outcome.event` stays NULL).
16. `Stream` has no raw `u64` draw; the patch RNG seed is assembled from two unit draws.

## Cargo
17. `indexmap` is declared for we-sim but unused (BTreeMap everywhere); it can be dropped from the crate manifest.

## Pass 5
Resolved inside we-sim: rollups fold on a fixed block grid, run the Economy system per folded day (closed-form
background days) and grow population in closed form from an anchor (`daily::grow_population`); the mean MET of the
body step adds the resting baseline only for minutes no verb covered; cataclysm queries use
`cataclysm::years_of(epoch, at)`; `apply_effects` prechecks the whole batch (items, place states, whereabouts,
unknown persons, knowledge values) before any write; `Effect::Move` relocates a placed person; patch deaths and
observations reach the world; the commute lead comes from the new `oracles::RoadOracle` (`GraphRoads` over
we-space place graphs); daily illness exposure from people in the same place.
28. we-sim / we-world: `WorldOracles.roads` must be filled by we-world with the site place graphs
    (`GraphRoads { graphs, opts }`); until then the commute lead is 0 (w1 3.14 "unknown").
29. we-body: w1 3.15 b (poison rows of the last scene) and c (wounds outside the wound schema are a gap) live inside
    `Body::step`; a `BodyEvent` for an invalid wound row would let we-sim record the gap the spec asks for.
30. we-hazards / scene layer: s10 3.10 scene-time hazards (harm to scene actors at the start minute, cues) need the
    scene window; we-sim only skips scene-held persons in `local_day`. Open wild patches are not treated as scenes.
    - OPEN: `DailySystem::Hazards` steps the local day that has just ended, so the events of the current day are
      not in the ledger while a scene of that day runs; a scene meets only an event carried over midnight (a
      tsunami arriving the next day, a long storm). Wanted: draw the events of a day at its start and apply
      each consequence when the clock passes the start of the event.
    - OPEN: the daily pass marks an event `done` at midnight, also for people an open scene still holds; who the
      scene did not settle by then is never settled.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 17 - `indexmap` is gone from the workspace.
- RESOLVED: item 15 (the instant part) - `daily::advance_timed` / `catch_up_timed` return every event with the instant it happened at; we-world logs them with it (`Engine::log_sim_at`).
- PARTLY: item 9 (calibration of drink/eat) - the daily tick still supplies the shortfall; the ration is now never below the body's own need (`daily::ration`), which stops children starving. The 250 ml drink is unchanged: an embodied person stays "thirst: strong" after one drink.
- OPEN: every other item (law bridge, polity facts per year, muster, sides, patch ground, perception of patches, ties bases, wound kinds, store-owned effects, gear, raw u64 draw, hazards queries, door overlays) - not implemented; workarounds stay.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 5 (part) - `WeatherSample.snow_mm_h` (serde default 0) is filled from the hourly weather; observe and the surround split rain and snow with it.
- RESOLVED: whereabouts - the daily hook prunes `WhereaboutsRegistry` and the registry serialises as pairs (see we-world 1).
- RESOLVED: transit mode - `TransportMode::of_travel` replaces the local mapping (Bicycle is a contract mode now).
- OPEN: law bridge (1), polity facts per year (2, 19), muster cards, sides, items 6-27 except those above, thirst calibration (9).

## Integration round 3 status (2026-12-20)

- RESOLVED: item 9 (thirst calibration) - a drink takes at least the verb's 250 ml and up to the felt deficit (`Reserves::drink_to_satiety_ml`, at most `DRINK_BOUT_MAX_ML` = 1 l); the observation reports the felt thirst (`NeedsView.felt_water_level`: the deficit less water already in the gut). An embodied person no longer stays "thirst: strong" after drinking. Test `a_drink_quenches_felt_thirst_before_absorption`.
- RESOLVED: item 12 - `Reserves::owed_kcal` / `owed_water_ml`; `daily::ration` uses them.
- RESOLVED: item 16 - the patch RNG seed is one `Stream::u64` draw.
- RESOLVED: item 20 - `SettlementCtx.hearths` documents that an empty list switches the hazards house-fire roll off; we-sim passes `NO_HEARTHS`.
- RESOLVED: items 21 and 25 - `CataclysmWorld::acting(lat, lon, t0, t1, ..)` and `day_at` list every node acting at a point at any time of a window (level = highest inside the window); `cataclysm_day` uses them instead of three samples.
- RESOLVED: item 22 - one `WoundId` (`we_core::id::WoundId`, re-exported by we-checks and we-contracts; derivations in the `we_checks::WoundIds` trait); the raw-u64 conversions are gone.
- RESOLVED: item 24 - `Effect::ItemHidden { item, hidden }` (owner Space); `hide_item` lays the item down and hides it, other moves of a hidden item show it again. Test in `store_effects_are_applied_and_checked_before_writing`.
- RESOLVED: item 8 (doc line on `DailyWorld::view`).
- RESOLVED (findings from the demo): (a) `sim.work.deduction_failed` - a fine now takes at most the cash on hand; (b) the real cause: no NPC was ever walked to its workplace, so every employed NPC was judged absent every workday (strikes in the hundreds) and fined. An NPC's finished `work` act now counts as its arrival (`arrived_work`); in a 40-person year 4872 attendances arrived, 9 absent.
- OPEN: law bridge, polity facts by year (2, 19), guard strength (18), patch perception (7), item 23 (gear truth), 26 (per-site food deficit), 27-30.


## Integration v2, we-sim fixer attempt 1 (2026-12-21)

Fixed inside we-sim (each with a test in `src/tests_v2.rs` that fails on HEAD; checked on a
`git archive HEAD` copy):
- life:WB-01: `daily::ration` closes the loop on the body's store (spend over the span in standard
  days, capped per kg, less store and gut); a meal is eaten only up to a full store
  (`effects` NeedKey::Hunger); `Cost.effort_kcal` from `we_body::needs::effort_kcal`.
- life:WB-02: the free ration only on off-screen days (`offscreen_fed && !onscreen`); household
  purse (`household`: a member plans with and pays from its own then the head's cash and goods;
  the NPC planner sees the pooled economy).
- life:WB-04 (`hazards::site_dice`), life:WB-05 (`hazards::sim_footprint_km`), stubs:S12 (catch-up
  through `hz::daily`, missing hourly weather on a catch-up day is a gap; outdoor places still open).
- stubs:S8 (`SimEvent::FineUnpaid` + an obligation to a boss who is a person; WorkIncident events),
  stubs:S11 (handler post-steps after the batch: talk ties with TieChanged events, rent paid-to,
  sleep growth), stubs:S13 (turn/knock/ring/look_out answer no_engine), stubs:S14 (economy day
  rolled back on a refused batch), F2 (sleep growth on the household path and the background
  day's gains reported), F3 (traits, partner_close), F4 (decayed fear; `flee` verb + Role::Flee),
  F12 (kin bases where a tie is created: talk and the router's mind batch), WSPEC-02
  (`contest_after` through we-checks contests), WSPEC-06 (`agents::role_road_minutes`; the queue test is FIXED IN CODE, NOT BUILT YET: see
  "chunk r1-far-skip-rollup" below),
  WSPEC-08 (`polity::muster_gear`), WSPEC-10 (no place events -> not judged; the NPC fake arrival is removed).

Behaviour changes other crates will see (goldens may move): fed only off screen, eat-to-satiety,
hazard dice per site and the simulated footprint, hazard catch-up, attendance
not judged for jobs without a workplace (gap `sim.work.no_place_events`), contest verbs can fail,
new catalogue verb `flee`, new event `SimEvent::FineUnpaid` (kind `sim.fine_unpaid`). With these,
we-world `tests/golden/scenes.json` (controlled_seed9, fight_seed5) and the genesis_full golden
no longer match; they were not re-blessed here (outside we-sim).

New requests:
31. we-body / we-checks (tests:TW-09): the body's heat balance makes a resting nude person neutral
    near 20.5 C (`we_checks::cold` SUSTAINED_FACTOR 1.3, TISSUE_R 0.09, no respiratory or skin
    diffusion losses), against about 28-29 C in people. An ISO 7730 comfort rule for `dress_clo`
    (PMV = 0: 1.09 clo at 21 C, 1.2 met, still air; 2.8 clo at 14 C at rest) was tried: in hourly
    steps a resting adult at 14 C then sweats about 6 l a day and dies of thirst on day 2, so it
    was reverted. Please add the evaporative and respiratory heat losses (ISO 7730 terms) or fix
    the constants, so that clothing can follow a comfort reference.
32. we-links / we-world (F4): raise fear (`we_mind::effects::raise_fear`) from fight morale, scene
    threats and hazard harm; we-sim now reads the decayed fear and has a `flee` verb.
    - Hazard harm, the fear: DONE in we-sim (`hazards::frighten`, called for local hazards, household
      fires and cataclysms; DECISIONS 25, owner to confirm; `f4_*` tests in `src/tests_v2.rs`,
      `cataclysm_survivors_are_frightened` in `src/tests_pass3.rs`).
    - Hazard harm, the flight and the way back: DONE in code, not built yet. `action::flee_target` leads out of a
      lost home (to the hosts, else to the nearest outdoor place, `RoadOracle::nearest_outdoor`), and
      `hazards::break_off` ends the current action and wakes the NPC at the minute of the fear
      (`f4_a_panic_in_a_lost_home_runs_into_the_street` runs both through `daily::advance`). Flee scores above
      every other role (we-mind `agency::choose`). `action::way_home` leads back under a roof for the household
      verbs, from wherever the person stands.
    - Hazard harm, the place: OPEN. `hazards::local_day` puts every resident at home (`PersonInfo.place =
      hazards::home_on(..)`: their home on the settled day, never a ruin they left before it, also when the
      place graph is not rebuilt yet) and `wide::house_fires` takes everyone with the address, whatever
      `st.whereabouts` says, so harm and fear are judged at home also for who was elsewhere. Needs the place
      graph of item 35.
    - Hazards inside a scene: DONE in code, not built yet. we-links stores the fear when a person leaves
      (`hazards::leave`) or at scene end, burns in a place on fire by a hazard included; we-world logs it and breaks
      off the old action after the release (`Engine::act_on_fear`). It checks everybody the scene releases, so fear
      that the daily pass stored during the scene (household fires) breaks off the old action too.
    - The other way round: DONE in code, not built yet. A controlled person outside a scene is shown the state of
      the stored fear (`we_links::population::felt_fear`), and everybody enters a scene in that state
      (`we_links::population::actor_of`). Only the view is done. OPEN, owner: the fear of the daily pass does not
      interrupt a controlled person who is busy, so they usually see it only after it has calmed (DECISIONS 25,
      requests/we-world.md).
    - DONE in code, not built yet: a person who leaves a scene is written into the `applied` set of the site ledger at
      once (`hazards::leave`), so a daily pass before the end of the scene does not settle the same event for them again
      (we-world `who_left_the_scene_is_not_struck_again_at_midnight`).
    - DONE in code, not built yet: `homes::plan` and `homes::assign_new` avoid every lost address (`wide.damage`, level
      `DISPLACE_LEVEL` or more; hazards write that row for the address a person loses, as household fires do).
      A full street leads on to the next streets, then to the next flat numbers; a settlement with no free address
      leaves people without one, with the gap `sim.homes.no_address` (once per site).
    - OPEN: the damage rows (`HazardLedger.damage` of level 3 or more and `wide.damage`) are never cleared, because
      nothing rebuilds a house, so a lost address stays out of use for good. `homes::plan` also gives no address to a
      household whose head is itself placed later in the same plan.
    - OPEN (we-links / we-world): fight morale and the non-hazard threats of scenes do not raise the stored fear.
33. we-world (WSPEC-05): a trip port for `travel` (society `trip`: same-landmass check, rail by
    tech, minutes and mode) and a transit between sites; we-sim has no political map.
34. we-links / we-body (REQ-LINKS-11): a population port (PopulationParams of a site and the
    parents' profiles) for `make_profile` in `add_person` and births.
35. we-world / we-space / we-contracts (REQ-WORLD-5, S12 outdoor part): one Address type and a
    cached site place graph in WorldState, so hazards can place people outdoors and at work.
36. we-mind (WB-11, WB-13, WB-03): diminishing returns or decay for close/trust (owner decision,
    s07 says no decay), trade and gift verbs for the planner, recurring household sinks.
37. we-sim / we-world (WSPEC-07): real shelter from the person's home (is there a dwelling, its
    fuel) and clothing from owned gear instead of the universal hearth floor and `dress_clo`
    optimiser; w1 7.3 says one outside sample also indoors, so the sheltered day needs an owner
    decision recorded in DECISIONS.md (outside this crate). (The WSPEC-09 half is done in attempt 2.)


## Integration v2, we-sim fixer attempt 2 (2026-12-21)

Fixed inside we-sim (tests in `src/tests_v2.rs`):
- spec-world:WSPEC-09: the daily body tick lives the day in slices of at most 60 min
  (`sky::shelter_slices`, `daily::step_sheltered`): the dwelling's air and water vapour follow
  each slice's outside sample as a first-order lag (`DWELLING_TAU_H` 24 h [unverified]) from the
  day's mean; the day's gut contents are released slice by slice in proportion to time (else
  the whole day's food is absorbed in the first hour and overflows into fat). The heatstroke of
  the earlier try came from putting the noon vapour of a hot humid day into the cooler room
  (rh 1.0); with lagged vapour the we-world `determinism` tests pass (4 passed).
  Test `wspec09_the_body_follows_the_weather_within_the_day`.
- spec-world:WSPEC-04: `law::consequences` is `we_society::law::consequences` recomputed at intake
  with the tellers and `law::settlement_law` (guard, settled area of the residents);
  the interim 30 min / 90 min table is gone. Test `wspec04_law_steps_come_from_the_society_chain`.
- spec-mind-perc:F10: `vital::person_name` goes through `NameService::person_name` /
  `person_names_unique` with the kin graph (father's and mother's lines and given names,
  grandparents as namesakes, the spouse's family name, unique given names among living siblings);
  births record the parents before naming. Language: `LanguageId::base` of the site's `name_lang`;
  nothing in the workspace calls `split_language`, so no site has a daughter language to pick.
- requests:REQ-LINKS-11 (births half): `PersonInit.mother/father`; `add_person` passes the recorded
  parents to `make_profile` (heredity). Test `f10_a_newborn_is_named_and_built_from_its_parents`.

Still open (new):
38. we-world / we-sim (life:WB-03 sinks): a tax rate in `PolityFacts` (we-society `StateCard.tax`) so
    a household can pay its polity; adding the field breaks the struct literals in we-world
    genesis.rs and we-links tests, and w1 has no person-level tax rule (owner decision).
39. OPEN - we-mind / we-sim (requests/we-hazards.md 6): no purchase reads the grain price of a site.
    `we_sim::hazards::grain_price_factor(st, site)` (the local drought shock times the cataclysm food shock) is called
    only from tests, and `we_links::hazards::price_factor` has no caller. Food is priced by we-mind
    `person::money::unit_price` / `meal_price` from the reference income alone (`person/verbs.rs`, `agency/planner.rs`,
    `agency/background.rs`), so groceries cost the same in a famine, and `sim.hazards.grain_demand_elasticity` changes
    only the number in the ledger and the `price_shock` log row. Needed: a food price factor in the verb, planner and
    background contexts, filled by we-sim from `grain_price_factor` and applied to groceries, portions and eating out,
    with a test that a purchase costs more in a drought and follows the configured elasticity. Owner decision first: the
    share of the grain factor that reaches the price of a meal (at the default elasticity -0.3 a loss of half the
    harvest gives a factor of 10.08, while food is about 13 % of income). Moves goldens.
40. OPEN - we-sim (follows from DECISIONS 25, off-screen clocks; found by reading, not run): a prisoner on an Active
    site is no actor of the NPC loop (`agents::actors`), so `plan.busy_until` stands still for the whole custody.
    `law::free` does not move it, so after the release the NPC loop acts out the days in prison one by one, with their
    hunger. A discharged soldier had the same fault. Needed: the release goes through `daily::pass_off_screen` at the
    midnight of `law::step`, with a test like `polity` `a_discharged_soldier_brings_no_hunger_home`. Moves goldens
    of windows with a release.
41. OPEN - we-sim (known limit of DECISIONS 26, folded days; found by reading, not run): `household::purse_head` decides
    "same roof" by the raw `ext.home`, which names a lost home until the place graph is rebuilt, and nothing rebuilds it
    inside a fold. Who loses a home there and moves in with the household head shares the purse only after the fold.
    Needed: compare the present dwellings, as `hazards::home_on` does, with a test of a home lost inside a fold. We-world
    `the_place_graphs_follow_the_homes_inside_a_long_skip` proves the refresh at each midnight by the shared purse, so
    it then needs another witness.
42. OPEN - we-sim (known limit of DECISIONS 26, sampled days; found by reading, not run): `daily::sampled_economy` does
    not apply the goods and the money of a sampled day to its copy of the economy, so all 7 sample days start from the
    same larder: with food in it at the start the days have no food cost at all, with an empty one about double. Needed:
    apply the effects of each sampled day to the copy, with a test that compares the sampled cost of a stretch with the
    cost of the same days lived one by one, for a full and for an empty larder.


## Integration v3, chunk r1-far-skip-rollup (2026-12-25)

All of this is FIXED IN CODE, NOT BUILT YET: written and checked by reading only. Nothing was compiled, no test was run
and no golden was blessed. The rules are in DECISIONS 26.

- goldens:G6 (far skip): see requests/we-world.md, "goldens v3".
- life:WB-12: an off-screen day has the talks the NPC queue would choose (`contacts::off_screen_day`) before the decay of
  ties, and a folded day also runs the weather and the hazards of its day (`daily::folded_day`). Tests:
  `a_month_off_screen_brings_people_as_close_as_a_month_on_screen` (skip and live over 30 days, closeness of all pairs),
  `wb12_a_folded_month_is_the_month_lived_day_by_day`, `wb12_the_folded_days_of_a_two_year_skip_have_weather_hazards_and_ties`,
  `folded_days_have_the_ties_weather_and_hazards_of_simulated_ones`; through the engine, we-world tests/skip_live.rs
  `a_skipped_month_talks_and_spends_like_a_lived_one` and `a_skipped_month_has_the_weather_and_hazards_of_a_lived_one` (30 days,
  skip against live; no fold in them). Their bounds come from the rules, not from a run: both print their numbers.
- Found in review and fixed: paydays, incomes and rents of Statistical years lapse instead of being paid at the return
  (`daily::lapse_dues`), and those of sampled days are paid exactly by whole periods, outside the scaled sample
  (`daily::settle_periodic`); wounds and illnesses pass in these stretches, at each local midnight of a Statistical site
  (`daily::statistical_step`, so a split of the skip changes nothing:
  `a_split_far_skip_has_the_same_wounds_and_illnesses`) and at once in the sampled days (`daily::settle_unwell`);
  attendance is not judged on days nobody acted on; the owner of a site is read on its first refresh of each year at
  every level of detail (`polity::refresh`); ties fade by their half-lives (requests/we-mind.md item 10). Tests: DECISIONS 26.
- spec-world:WSPEC-06: the queue runs the request at pm + road. Tests in `agents::tests`:
  `wspec06_the_queue_runs_work_at_pm_plus_road`, `wspec06_who_leaves_in_time_starts_with_the_shift`,
  `wspec06_only_a_role_done_elsewhere_waits_for_the_road`, `wspec06_the_chosen_minutes_include_the_road`. By reading, they
  fail without the `road_minutes` override of `Daily`. For the build step: remove the override in a scratch copy once and
  see them fail.

Golden keys expected to move (by reading, not observed):

- By the stored form: every fingerprint, the `genesis` keys too. `SNAPSHOT_FORMAT` is 6 and the snapshot has the new field
  `roster`. The comparison without the stored form (next section) takes both out; the rest of this list is what should
  still move there because of this chunk.
- `planet_s1_p8.y1000`, `planet_s2_p8.y1000`: certain. The sites settle 999 years one by one (population, owner and wars of
  the year, cataclysms and their dead), the home site settles its missed days at the return, and a new generation of
  residents lives there, where the old end state had nobody alive. The paydays and rents of the skipped years lapse, and
  the local hazards of the last year fall on the survivors at the return. If somebody is hurt or ill when the skip starts,
  also the order of the deaths, the body cursors, and no infections in the last partial year.
- `planet_s1_p8.y1`, `planet_s2_p8.y1`, `bare_s3_p40.y1`: the window is a long skip of 335 days with every site in Background.
  Its days now have off-screen talks, so the ties of people who share a site differ. Folded days are not a reason here
  unless the planet has a very short day: with `max_catchup_days` 400 a skip that ends 365 days after genesis folds only
  if the longest local day of its sites is at most 657 minutes. In the planet windows a site whose country changes at a new
  year now follows its new owner (wars end, soldiers come home), and it is no `sim.polity.unavailable` gap any more.
- Any window with a fear, respect or grudge on a tie: such a scale now keeps its value and anchor in the snapshot and
  fades by its half-life; the daily call used to store the rounded value with a new anchor.
- `after_30h` of `genesis.json`, `planet_s1_p8.d1`, `.d30`, `planet_s2_p8.d1`, `.d30`: only if off-screen contact reaches them,
  that is, if at least two genesis relatives live together in one Background settlement. The home site is Active in
  these windows and its talks are acts, as before.
- `bare_s3_p40.d1`, `.d30`: the bare world has one site and it is Active, so only the ties above can move them.
- `scenes.json`: no reason in this chunk apart from the stored form, and the ties above if a local midnight passes.


## Integration v3, chunk r1-hazards-places: goldens (2026-12-24)

Read from the code only; nothing was built, run or blessed. For the build step:
- Every fingerprint moves: `SNAPSHOT_FORMAT` went 4 -> 5 (an open scene's hazard state carries its ledger
  offset) and the format is part of the hashed snapshot. That is `genesis` and `after_30h` of `genesis.json`,
  every key of `crates/we-world/tests/golden/matrix.json`, and `fight_seed5` and `controlled_seed9` of
  `scenes.json`. The other keys are not fingerprints: `seed`, `persons`, `subdiv` and `year` of `genesis.json`
  must not move, and `fight_scene_events` should not (below).
- The layout of this chunk is format 5 (6 with `Snapshot.roster` of chunk r1-far-skip-rollup) and the decision is DECISIONS 25 since main (names round: format 4, entry 24) was merged
  into fix/r1-far-skip-rollup. Both numbers stay provisional until this reaches main: every branch that changes the
  saved layout takes the next format free on main at its merge. Two layouts under one number are not always a git
  conflict, and a save of one would pass the format check of the other.
  No list of the branches is kept here, because it goes out of date. Before a merge, list who claims which number;
  this reads the worktrees, so it also shows numbers that are not committed yet (run it in any worktree):

  ```sh
  git worktree list --porcelain | sed -n 's/^worktree //p' | while IFS= read -r d; do
    grep -HE 'const SNAPSHOT_FORMAT' "$d/crates/we-world/src/engine.rs"
    grep -HoE '^(2[4-9]|[3-9][0-9])\. .{0,80}' "$d/DECISIONS.md"
  done
  ```

  With another number, update the constant and its doc comment (we-world engine.rs), the entry in DECISIONS.md and the
  note above it, every place that cites `DECISIONS 25`, and this section.
- Every planet fingerprint after the first local midnight also moves for certain, whatever happened in the world:
  `after_30h`, and `.d1`, `.d30`, `.y1` and `.y1000` of `planet_s1_p8` and `planet_s2_p8`. The first daily pass of a
  site stores `SiteState.hazard_site` (`we_sim::hazards::local_day`), and `we_hazards::local::site_of` now always
  fills its new field `Site.t_cold_c`. The `.d1` windows contain a daily pass: they need `sim.weather`, which only
  that pass reports. `after_30h` is the world of `planet_s1_p8` (same `genesis` hash) six hours after `.d1`.
- To tell the wanted changes from others, compare in a scratch copy (never commit it, never bless from it) that
  takes out the changes of the stored form. Run only the golden tests there:
  - `SNAPSHOT_FORMAT` back to the number the goldens were blessed with (4), and the field `roster` out of
    `SnapshotRef` (chunk r1-far-skip-rollup, format 6, DECISIONS 26);
  - `#[serde(default, skip_serializing)]` on `Site.t_cold_c` (we-hazards local/site.rs). The value stays in memory,
    so the building classes are still those of the real climate; do not set it to another value instead (only for golden
    runs that do not reload a snapshot: a reload would read 0.0 C);
  - `places: None` in `Engine::snapshot_bytes`: `Snapshot.places` is new and is written when homes, births or
    deaths have changed since the place graphs were last rebuilt;
  - `#[serde(skip_serializing_if = "we_contracts::validate::is_default")]` on `SimConfig.hazards` (we-sim oracles.rs):
    the stored engine config now writes `"hazards": {"grain_demand_elasticity": null}`, a key the old config did not
    have, so without this step the `genesis` keys move too;
  - an always empty `hazards_applied` map back in `LinkWorldData` (we-links registry.rs): the old layout wrote the key
    in every snapshot, and this branch has removed the field.
- What the scratch copy should show:
  - The `genesis` keys (`genesis.json` and `*.genesis` of the matrix) do not move: no day has passed, no site has
    its `hazard_site` yet and no scene is open. If one moves, it is not a change this chunk explains.
  - `after_30h` and the later `planet_*` keys may still move, now only by behaviour: the stored hazard fear
    (`mind.fear`), broken-off actions and flights, and the building and roof classes (quake, wind, ash and ember
    outcomes, and what follows from them). Also by the new gap rows below, the ids of all wounds
    added by an effect (`daily::wound_body` now derives them from the body, the instant and an index) and the infection,
    clearing and sepsis dice keyed by them, NPCs who go home for household verbs from wherever they stand, the rank of
    Flee, the stored field `Displaced.home`, the new `wide.damage` rows of homes lost to a hazard and the other addresses
    that follow from them, and the new fields of a scene open at that instant (`HazardScene`),
    and the cause of a death in a scene: it is logged as the link reports it, in the text of the daily pass (for example
    `sweptbywave`), instead of "scene"; a death that neither a link nor the body explains is logged as `unknown` with the
    gap `world.scene.death_cause`. Name the cause of each key from a diff of the snapshots before a bless; a key that
    moved with none of these is a determinism break or an unwanted change.
  - `scenes.json` and the later `bare_*` keys may move by the gap log: we-world now logs the gaps of the scene
    links, and a bare world has no hazard site and no hourly hazard weather (`hazards.no_site`,
    `hazards.no_weather`), so the rows are in `WorldState.gaps` once a scene has opened. The wound ids and
    open-scene fields above apply here too, and so does the walk home for household verbs. `hold.no_flee`,
    `beast.wants_fight` and `society.order_unheard` are no gaps any more (a holder's refused fight move `flee` is
    now a private fight row `holds_ground`, which we-world logs as `MoveFailed` with the cause `holds_ground`), a fight now logs the gap events of its moments, and `LinkConfig` has lost a key that was always null. Hazards and
    household fires do not run without a planet, so they frighten nobody in a bare world. `fight_scene_events` counts `WorldEvent` rows with a scene, not gaps, and
    should stay.
- `planet_s2_p8.y1` needs a `hazard:place_burning` event, and a bless cannot repair a missing one. The ember
  chance of an indoor place is now times 0.5 (earthen, masonry) or 0.2 (concrete) on the same draw, so a
  wildfire that lit a home there may no longer do so; a lightning roof strike does not depend on the class.
  Please check that the need still holds. If it does not, choose another seed or window that has a burning
  place; do not drop the need. Check `hazard:place_damaged` in `planet_s1_p8.d30` in the same run.
- The `.y1` windows of matrix.json contain a long skip of 335 days. It now runs in slices of a standard day
  with the place graphs refreshed at each midnight (`Engine::long_skip`), and the links daily and the due act effects
  run day by day in it, so their events and state can move apart from the changes of the stored form; `.y1000` starts
  from the `.y1` state and can move with them. The people of a site out of focus also carry other clocks now:
  `plan.busy_until`, the anchors of their needs and the agenda go along with every advance, not only with a fold
  (`daily::pass_off_screen`), so any key whose window has a Background or Statistical site with people moves, and so
  does one in which a war ends and soldiers are discharged. After a skip the NPCs of the home site act from its end on instead of acting the skipped hours out again.
