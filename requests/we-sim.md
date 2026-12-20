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
