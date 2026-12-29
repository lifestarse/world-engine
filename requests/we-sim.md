# Requests from we-sim (wave 4)

Pass 3 status: items 3 (muster rules: `levy_rule`, `draft_eligible`, `muster_size`, `enlist` now come from `we_society::muster`), 4 (`polity::settle_engagement` runs `we_society::engagement::{tally, war_delta, side_country}`), 6 (`PatchGround::from_refined` / `of_planet`, `PatchGround::eco_of`, `planet_land_means`, `daily::open_patch`; the wild patch was deleted 2026-12-29, never reached by a running world), 14 (`gear::materialize_items`: carried catalogue gear is real `ItemRegistry` items, synced daily from the counters) and 15 (`events::to_event` / `emit_all`: `SimEvent` is an `EventPayload` of kind `sim.event`, gaps become `core.gap`) are resolved inside we-sim. Item 13 is partly resolved: ItemState, ItemMoved, ItemMade, Transit, Posture, Aid, PlaceState and Trace are now applied by `apply_effects` (preconditions checked before any write) and reported as `SimEvent::Applied`. Door, Grab, Hidden, Lie, Signal, Text, Process and Forced are still routed.

## New in pass 3
21. we-hazards: `CataclysmWorld::exposure` reports only nodes with a death share; non-lethal nodes (ash fall, crop failure without deaths) reaching a site are invisible to the daily step. A per-point "nodes acting in [t0, t1]" query would let we-sim report every onset.
22. we-checks / we-body: `Body::aid` takes `we_checks::WoundId` while `Effect::Aid` carries `we_contracts::keys::WoundId`; we-sim converts by the raw u64. One shared id type would remove the conversion.
23. we-space: gear items are derived from the `econ.stock` counters; an `ItemMoved` that takes a gear item off its person is undone at the next daily sync because the counter still counts it. Wanted: a rule for which side is the truth (or a counter change emitted with every item move).

Pass 2 status: items 1 (qualify/sentence now call `we_society::law::qualify` + `CulturePack::default_pack()`), 2 (`we_sim::society::PolityTimeline` records `PolityWorld` state cards per year and implements `PolityOracle`), 5 (`we_sim::weather::EngineWeather` implements `WeatherOracle` over `PlanetModel.weather`), 10 (`we_sim::kin::kin_bases`) and 17 (indexmap dropped from the we-sim manifest) are resolved inside we-sim. The rest stand.

## New in pass 2
18. RESOLVED (DECISIONS.md 67, society-port-planet#24; merge 12f998f): the guard of a site is that of its settlement card (`PolityOracle::site_guard` over `PolityQuery::settlement_guard`); `GUARD_SHARE_OF_ARMY`, `guard_of` and `PolityFacts.guard` are gone. Test: `polity::tests::an_offence_meets_the_guard_of_its_settlement`.
19. we-society: `PolityWorld` answers only its current year; a read-only `state_card_at(id, year)` over history would let `PolityTimeline` avoid advancing a world copy.
20. we-hazards: `daily` steps house fires itself; we-sim passes no hearths because its own household fires are rolled per address in `wide`. A flag to disable the internal house-fire roll would make this explicit.

## Pass 4
Resolved inside we-sim: item 3 (`guests::muster_cards` / `materialize_recruit` call `we_society::muster::muster`; `guests` was deleted 2026-12-29, never reached by a running world),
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
   `PolityFacts { polity, population, army, wars, allies, conscription }` (or the trait implemented upstream).
3. (`guests` was deleted 2026-12-29, never reached by a running world.) Muster cards. `guests::materialize(GuestSource::Muster, ..)` takes a ready `MusterCard`; the roster generator
   (`we_society::muster`) is not called from we-sim.
4. Sides / engagement. `polity::sides_for`, `stance`, `apply_engagement` are local; they should become thin calls
   into `we_society::sides` / `engagement`.

## we-cosmos / we-world
5. `WeatherOracle` adapter: `at(lat, lon, Instant) -> Option<WeatherSample { air_c, rh, wind_m_s, cloud, precip_mm_h }>`
   over `PlanetModel.weather`. Without it the daily body tick reports the gap `sim.daily.no_weather` and household
   fires report `sim.wide.no_weather_or_sky` (no guessed weather).
6. (The wild patch was deleted 2026-12-29, never reached by a running world.) Conversion `we_environ` ground / `planet.refine("street", 41)` -> `we_sim::patch::PatchGround` (41 x 41 tiles and
   biomes, mean temperature, day length, longitude) and the `Eco` richness inputs (planet and local precipitation and
   temperature).

## we-perception
7. (The wild patch was deleted 2026-12-29, never reached by a running world.) Patch perception uses an interim local rule (`patch::PatchRun::sense`): light- and size-based sight range, point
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
    - RESOLVED (merge 8161df5): c, as the world gap `sim.body.wound_row` (r1-body-wiring section below). OPEN: b.
30. we-hazards / scene layer: s10 3.10 scene-time hazards (harm to scene actors at the start minute, cues) need the
    scene window; we-sim only skips scene-held persons in `local_day`.    - MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 65 as amended; not built yet): the events of a local day are drawn when it begins, and each
      strikes once, when the clock passes its minute: outside scenes by the world, in a scene by the scene. Nothing is marked done for
      people whom nobody has settled yet.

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
- OPEN: law bridge, polity facts by year (2, 19), patch perception (7), item 23 (gear truth), 26 (per-site food deficit), 27-30.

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
  through `hz::daily`, missing hourly weather on a catch-up day is a gap; the outdoor places are in the hazard pass (built and tested at
  454b529), and people meet a hazard where they were at its own minute: see the r1-space-place-graph section below).
- stubs:S8 (`SimEvent::FineUnpaid` + an obligation to a boss who is a person; WorkIncident events),
  stubs:S11 (handler post-steps after the batch: talk ties with TieChanged events, rent paid-to,
  sleep growth), stubs:S13 (turn/knock/ring/look_out answer no_engine), stubs:S14 (economy day
  rolled back on a refused batch), F2 (sleep growth on the household path and the background
  day's gains reported), F3 (traits, partner_close), F4 (decayed fear; `flee` verb + Role::Flee),
  F12 (kin bases where a tie is created: talk and the router's mind batch), WSPEC-02
  (`contest_after` through we-checks contests), WSPEC-06 (`agents::role_road_minutes`; RESOLVED with its queue tests in merge a48d397: see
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
    PARTLY: the warm branch of we-body has the respiratory and skin diffusion losses (`thermal::insensible_w_m2`), so the
    body has a comfort band: at rest in still air it neither shivers nor sweats from 0.55 to 2.2-2.6 clo at 14 C and from 0 to
    0.9-1.3 clo at 21 C, by humidity. Only the shivering edge (`we_checks::cold`) counts none. `dress_clo` takes the lower edge
    on purpose (DECISIONS.md 21). OPEN: what ISO 7730 clothing needs, the area factor in the dry path and sweat litres that
    use the vapour permeability of the clothing (`thermal::clothed_eff` is still (1 - rh)/(1 + clo)).
32. we-links / we-world (F4): raise fear (`we_mind::effects::raise_fear`) from fight morale, scene
    threats and hazard harm; we-sim now reads the decayed fear and has a `flee` verb.
    - Hazard harm, the fear: RESOLVED (merge 105d71a; spec-mind-perc:F4) in we-sim (`hazards::frighten`, called for local hazards, household
      fires and cataclysms; DECISIONS 29, owner to confirm; `f4_*` tests in `src/tests_v2.rs`,
      `cataclysm_survivors_are_frightened` in `src/tests_pass3.rs`).
    - Hazard harm, the flight and the way back: DONE (merge 105d71a). `action::flee_target` leads out of a
      lost home (to the hosts, else to the nearest outdoor place, `RoadOracle::nearest_outdoor`), and
      `hazards::break_off` ends the current action and wakes the NPC at the minute of the fear
      (`f4_a_panic_in_a_lost_home_runs_into_the_street` runs both through `daily::advance`). Flee scores above
      every other role (we-mind `agency::choose`). `action::way_home` leads back under a roof for the household
      verbs, from wherever the person stands.
    - Hazard harm, the place: RESOLVED (merge 0b40d43; DECISIONS.md 63). Before it,
      `hazards::local_day` put every resident at home (`PersonInfo.place =
      hazards::home_on(..)`: their home on the settled day, never a ruin they left before it, also when the
      place graph is not rebuilt yet) and `wide::house_fires` took everyone with the address, whatever
      `st.whereabouts` said, so harm and fear were judged at home also for who was elsewhere. OPEN: the place is the one at
      the end of the day, not at the hour of the event (r1-space-place-graph section below).
    - Hazards inside a scene: DONE (merge 105d71a). we-links stores the fear when a person leaves
      (`hazards::leave`) or at scene end, burns in a place on fire by a hazard included; we-world logs it and breaks
      off the old action after the release (`Engine::act_on_fear`). It checks everybody the scene releases, so fear
      that the scene did not raise breaks off the old action too.
    - The other way round: DONE (merge 105d71a). A controlled person outside a scene is shown the state of
      the stored fear (`we_links::population::felt_fear`), and everybody enters a scene in that state
      (`we_links::population::actor_of`). Only the view is done. OPEN, owner: the fear of the daily pass does not
      interrupt a controlled person who is busy, so they usually see it only after it has calmed (DECISIONS 29,
      requests/we-world.md).
    - DONE (merge 105d71a): a person who leaves a scene is written into the `applied` set of the site ledger at
      once (`hazards::leave`), so a daily pass before the end of the scene does not settle the same event for them again
      (we-world `who_left_the_scene_is_not_struck_again_at_midnight`).
    - DONE (merge 105d71a): `homes::plan` and `homes::assign_new` avoid every lost address (`wide.damage`, level
      `DISPLACE_LEVEL` or more; hazards write that row for the address a person loses, as household fires do).
      A full street leads on to the next streets, then to the next flat numbers; a settlement with no free address
      leaves people without one, with the gap `sim.homes.no_address` (once per site).
    - MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 90; not built yet): damage is repaired and the address comes back into use. It was: the damage rows (`HazardLedger.damage` of level 3 or more and `wide.damage`) are never cleared, because
      nothing rebuilds a house, so a lost address stays out of use for good. `homes::plan` also gives no address to a
      household whose head is itself placed later in the same plan.
    - DONE (28 Dec 2026, fix/r11-links; not built yet): fight morale and the non-hazard threats of scenes raise the stored fear (`body::fear_step` and
      `hazards::note_fright`).
33. we-world (WSPEC-05): a trip port for `travel` (society `trip`: same-landmass check, rail by
    tech, minutes and mode) and a transit between sites; we-sim has no political map.
34. we-links / we-body (REQ-LINKS-11): a population port (PopulationParams of a site and the
    parents' profiles) for `make_profile` in `add_person` and births.
35. we-world / we-space / we-contracts (REQ-WORLD-5, S12 outdoor part): one Address type and a
    cached site place graph in WorldState, so hazards can place people outdoors and at work.
    RESOLVED (merge 0b40d43) for the address and the graph, with a derived graph instead of a stored one. The
    outdoor part of S12 reaches outdoor workers since DECISIONS.md 65, see the r1-space-place-graph section below.
36. we-mind (WB-11, WB-13, WB-03): diminishing returns or decay for close/trust (owner decision,
    s07 says no decay), trade and gift verbs for the planner, recurring household sinks.
37. we-sim / we-world (WSPEC-07): real shelter from the person's home (is there a dwelling, its
    fuel) and clothing from owned gear instead of the universal hearth floor and `dress_clo`
    optimiser. The deviation from w1 7.3 (one outside sample also indoors) is recorded in DECISIONS.md 21, and the
    place graph is there (`WorldOracles::place_graph`); OPEN are the dwelling, the fuel and the owned clothing.
    (The WSPEC-09 half is done in attempt 2.)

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
    [28 Dec 2026, fix/r11-links, DECISIONS 84: the rate is known to the world (`PolityFacts.state.tax`, fact `polity.c<id>.tax`); collecting it waits for the rule.]
39. MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 95; not built yet); the owner may still set the number: `FOOD_GRAIN_SHARE` = 0.4 [unverified].
    At the default elasticity a lost half of the harvest gives grain x10.08 and food x4.63: food goes from 13 % to 60 % of the reference
    income. The request was (requests/we-hazards.md 6): no purchase reads the grain price of a site.
    `we_sim::hazards::grain_price_factor(st, site)` (the local drought shock times the cataclysm food shock) is called
    only from tests, and `we_links::hazards::price_factor` has no caller. Food is priced by we-mind
    `person::money::unit_price` / `meal_price` from the reference income alone (`person/verbs.rs`, `agency/planner.rs`,
    `agency/background.rs`), so groceries cost the same in a famine, and `sim.hazards.grain_demand_elasticity` changes
    only the number in the ledger and the `price_shock` log row. Needed: a food price factor in the verb, planner and
    background contexts, filled by we-sim from `grain_price_factor` and applied to groceries, portions and eating out,
    with a test that a purchase costs more in a drought and follows the configured elasticity. Owner decision first: the
    share of the grain factor that reaches the price of a meal (at the default elasticity -0.3 a loss of half the
    harvest gives a factor of 10.08, while food is about 13 % of income). Moves goldens.
40. RESOLVED (merge 12f998f, DECISIONS 66; hazards-places#13, #14): `law::free` passes the custody off screen, test
    `law::tests::a_released_prisoner_does_not_live_the_custody_again`; so does the entry into a scene (`law::pass_custody`), test
    we-world `a_prisoner_freed_in_a_scene_does_not_bring_the_hunger_of_the_custody`. The request was: a prisoner on an Active
    site is no actor of the NPC loop (`agents::actors`), so `plan.busy_until` stands still for the whole custody.
    `law::free` does not move it, so after the release the NPC loop acts out the days in prison one by one, with their
    hunger. A discharged soldier had the same fault. Needed: the release goes through `daily::pass_off_screen` at the
    midnight of `law::step`, with a test like `polity` `a_discharged_soldier_brings_no_hunger_home`. Moves goldens
    of windows with a release.
41. MENDED IN CODE (28 Dec 2026, fix/r11-links; not built yet; a home is lost from the minute it fell, DECISIONS 63 and 90) - we-sim (known limit of DECISIONS 60, folded days; found by reading, not run): `household::purse_head` decides
    "same roof" by the raw `ext.home`, which names a lost home until the place graph is rebuilt, and nothing rebuilds it
    inside a fold. Who loses a home there and moves in with the household head shares the purse only after the fold.
    Needed: compare the present dwellings, as `hazards::home_on` does, with a test of a home lost inside a fold. We-world
    `the_place_graphs_follow_the_homes_inside_a_long_skip` proves the refresh at each midnight by the shared purse, so
    it then needs another witness.
42. CLOSED (`daily::sampled_economy` was deleted 2026-12-29, never reached by a running world: every day of a fold is a folded day) - we-sim (known limit of DECISIONS 60, sampled days; found by reading, not run): `daily::sampled_economy` does
    not apply the goods and the money of a sampled day to its copy of the economy, so all 7 sample days start from the
    same larder: with food in it at the start the days have no food cost at all, with an empty one about double. Needed:
    apply the effects of each sampled day to the copy, with a test that compares the sampled cost of a stretch with the
    cost of the same days lived one by one, for a full and for an empty larder.

## Integration v3, chunk r1-far-skip-rollup (2026-12-25)

Merged into main in a48d397 (2026-12-26): life:WB-12, spec-world:WSPEC-06 and the far-skip part of goldens:G6 are RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3935 passed, 0 failed, 3 ignored, goldens included.

History: first build and run at 390c5a6 (2026-12-26): no warnings, 3248 tests passed, 7 failed.
Two of the seven are golden files only (`genesis_full`, `stage_env`), and `golden_matrix` failed on its needs and on its
goldens. No golden was blessed in that step (they were blessed later on 2026-12-26, see BLESS_LOG.md). The other causes were changed after that run:
- `the_statistical_tier_does_not_depend_on_how_an_advance_is_cut` (we-sim): the gap log depended on the cut, because the
  midnights of a Statistical site were no boundary of `next_boundary`. They are again.
- Seed 1 has no case to test in `a_settlement_follows_its_owner_when_its_country_dies` (now seed 7),
  `the_yearly_rows_of_a_far_skip_are_in_time_order` (now seed 2) and the war need of `planet_s1_p8.y1000` (dropped, seed 2
  keeps it): requests/we-world.md, "goldens v3".
- `a_skipped_month_talks_and_spends_like_a_lived_one`: the food of the dependents, counted in pieces, rose in the LIVE run
  (56 -> 66) while their cash fell (1500 -> 288), so the test no longer compares the food sums.

All of them pass on the merged tree. The rules are in DECISIONS 60.

- RESOLVED (merge a48d397), goldens:G6 (far skip): see requests/we-world.md, "goldens v3".
- RESOLVED (merge a48d397), life:WB-12: an off-screen day has the talks the NPC queue would choose (`contacts::off_screen_day`) before the decay of
  ties, and a folded day also runs the weather and the hazards of its day (`daily::folded_day`). Tests:
  `a_month_off_screen_brings_people_as_close_as_a_month_on_screen` (skip and live over 30 days, closeness of all pairs),
  `wb12_a_folded_month_is_the_month_lived_day_by_day`, `wb12_the_folded_days_of_a_two_year_skip_have_weather_hazards_and_ties`,
  `folded_days_have_the_ties_weather_and_hazards_of_simulated_ones`; through the engine, we-world tests/skip_live.rs
  `a_skipped_month_talks_and_spends_like_a_lived_one` and `a_skipped_month_has_the_weather_and_hazards_of_a_lived_one` (30 days,
  skip against live; no fold in them). Their bounds come from the rules, not from a run: both print their numbers.
- Found in review and fixed: paydays, incomes and rents of Statistical years lapse instead of being paid at the return
  (`daily::lapse_dues`), and those of sampled days are paid exactly by whole periods, outside the scaled sample
  (`daily::settle_periodic`, deleted 2026-12-29 with the sampled days, never reached by a running world); wounds and illnesses pass in these stretches, at each local midnight of a Statistical site
  (`daily::statistical_step`, so a split of the skip changes nothing:
  `a_split_far_skip_has_the_same_wounds_and_illnesses`) and at once in the sampled days (`daily::settle_unwell`);
  attendance is not judged on days nobody acted on; the owner of a site is read on its first refresh of each year at
  every level of detail (`polity::refresh`); ties fade by their half-lives (requests/we-mind.md item 10). Tests: DECISIONS 60.
- RESOLVED (merge a48d397), spec-world:WSPEC-06: the queue runs the request at pm + road. Tests in `agents::wspec06_tests`:
  `wspec06_the_queue_runs_work_at_pm_plus_road`, `wspec06_who_leaves_in_time_starts_with_the_shift`,
  `wspec06_only_a_role_done_elsewhere_waits_for_the_road`, `wspec06_the_chosen_minutes_include_the_road`. Checked in a
  trial run (2026-12-26, undone): without the `road_minutes` override of `Daily` all four fail.

Golden keys observed to move (390c5a6; blessed 2026-12-26, a reason per key in BLESS_LOG.md): `genesis` and `after_30h` of `genesis.json`, `controlled_seed9` and
`fight_seed12` of `scenes.json` (`fight_scene_events` stays 170), all 18 keys of `matrix.json`. Trial runs, undone: with
`SNAPSHOT_FORMAT` 14 and `Snapshot.roster` not saved only the four `.y1` and the two `.y1000` keys differ from main; with
the off-screen talks off as well, only the two `.y1000` keys.

Reasons by key (from reading; the trial runs above agree with them):

- By the stored form: every fingerprint, the `genesis` keys too. `SNAPSHOT_FORMAT` is 15 (main: 14) and the snapshot has the new
  field `roster`. The comparison without the stored form (next section) takes both out; the rest of this list is what
  should still move there because of this chunk.
- `planet_s1_p8.y1000`, `planet_s2_p8.y1000`: certain. The sites settle 999 years one by one (population, owner and wars of
  the year, cataclysms and their dead), the home site settles its missed days at the return, and a new generation of
  residents lives there, where the old end state had nobody alive. The paydays and rents of the skipped years lapse, and
  the local hazards of the last year fall on the survivors at the return. If somebody is hurt or ill when the skip starts,
  also the order of the deaths, the body cursors, and no infections in the last partial year.
- `planet_s1_p8.y1`, `planet_s2_p8.y1`, `planet_s12_p8.y1`, `bare_s3_p40.y1`: the window is a long skip of 335 days with every site in Background.
  Its days now have off-screen talks, so the ties of people who share a site differ. Folded days are not a reason here
  unless the planet has a very short day: with `max_catchup_days` 400 a skip that ends 365 days after genesis folds only
  if the longest local day of its sites is at most 657 minutes. In the planet windows a site whose country changes at a new
  year now follows its new owner (wars end, soldiers come home), and it is no `sim.polity.unavailable` gap any more.
- Any window with a fear, respect or grudge on a tie: such a scale now keeps its value and anchor in the snapshot and
  fades by its half-life; the daily call used to store the rounded value with a new anchor.
- `.y1` and `.y1000` of all scenarios: in a fold the bodies age at every folded day and in Statistical years at every
  local midnight, by a fold and by slices alike (DECISIONS 53, 60), so height and mass can differ in the last bits.
- `after_30h` of `genesis.json`, `planet_s1_p8.d1`, `.d30`, `planet_s2_p8.d1`, `.d30`: only if off-screen contact reaches them,
  that is, if at least two genesis relatives live together in one Background settlement. The home site is Active in
  these windows and its talks are acts, as before.
- `bare_s3_p40.d1`, `.d30`: the bare world has one site and it is Active, so only the ties above can move them.
- `scenes.json`: no reason in this chunk apart from the stored form, and the ties above if a local midnight passes.

## Integration v3, chunk r1-hazards-places: goldens (2026-12-24)

Read from the code only; nothing was built, run or blessed. For the build step:
- Every fingerprint moves: `SNAPSHOT_FORMAT` went 5 -> 6 (an open scene's hazard state carries its ledger
  offset) and we-sim `SAVE_FORMAT` 2 -> 3 (`Site.t_cold_c`, `Displaced.home`), and both numbers are part of the hashed
  snapshot. That is `genesis` and `after_30h` of `genesis.json`,
  every key of `crates/we-world/tests/golden/matrix.json`, and `fight_seed12` and `controlled_seed9` of
  `scenes.json`. The other keys are not fingerprints: `seed`, `persons`, `subdiv` and `year` of `genesis.json`
  must not move, and `fight_scene_events` should not (below).
- The format number and the DECISIONS entry of this chunk were renumbered when main was merged in (4 -> 6, 24 -> 29).
  Every other branch that changes the saved layout must do the same. Two layouts under one number are not always a git
  conflict (none when both sides changed the line to the same text), and a save of one would pass the format check of
  the other. No list of the branches is kept here, because it goes out of date. Before a merge, list who claims which
  number; this reads the worktrees, so it also shows numbers that are not committed yet (run it in any worktree):

  ```sh
  git worktree list --porcelain | sed -n 's/^worktree //p' | while IFS= read -r d; do
    grep -HE 'const SNAPSHOT_FORMAT' "$d/crates/we-world/src/engine.rs"
    grep -HoE '^(2[4-9]|[3-9][0-9])\. .{0,80}' "$d/DECISIONS.md"
  done
  ```

- Every planet fingerprint after the first local midnight also moves for certain, whatever happened in the world:
  `after_30h`, and `.d1`, `.d30`, `.y1` and `.y1000` of `planet_s1_p8` and `planet_s2_p8`. The first daily pass of a
  site stores `SiteState.hazard_site` (`we_sim::hazards::local_day`), and `we_hazards::local::site_of` now always
  fills its new field `Site.t_cold_c`. The `.d1` windows contain a daily pass: they need `sim.weather`, which only
  that pass reports. `after_30h` is the world of `planet_s1_p8` (same `genesis` hash) six hours after `.d1`.
- To tell the wanted changes from others, compare in a scratch copy (never commit it, never bless from it) that
  takes out the changes of the stored form. Run only the golden tests there:
  - `SNAPSHOT_FORMAT` back to 5 and `SAVE_FORMAT` (we-sim state.rs) back to 2, the numbers the goldens were blessed with;
    for chunk r1-far-skip-rollup (format 15, DECISIONS 60): back to main's number (14), and the field `roster` out of
    `SnapshotRef`;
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
- The need for a `hazard:place_burning` event moved from `planet_s2_p8.y1` to the new scenario `planet_s4_p8`
  (windows d1, d30, y1). Found in the runs of 2026-12-25 with the merged branch (this bullet is not from reading alone):
  seed 2 has no burning place in its first year any more. Its resident now leaves the quake-ruined home on day 24
  (DECISIONS 29), so the wildfire of day 184 finds no lived-in home there; the ember factor of the building class is
  not the reason. In seed 4 the wildfires of d171 and d187 each light a home. `hazard:place_damaged` in
  `planet_s1_p8.d30` still holds (3 events). A bless adds four new keys, which have no old value: `planet_s4_p8.genesis`,
  `.d1`, `.d30` and `.y1`; until then `golden_matrix` fails on them.
  Changed by chunk r1-society-port-planet (DECISIONS.md 52): the scenario is now `planet_s12_p8`. With the real planet
  columns the home of seed 4 lies elsewhere, and a flood drowns all 8 residents on day 29.5, so no lived-in home is
  left to burn. In seed 12 the wildfires of d228 and d233 each light a home, and one person dies in the year (run of
  2026-12-26, before the relatives were kept out of unlivable settlements).
  Changed by chunk r2-world (DECISIONS.md 65): the scenario is now `planet_s15_p8`. Lightning fires are rarer and
  nothing burns in seed 12 within the year. In seed 15 lightning lights a workshop in the settlement of a relative
  44 days after the genesis (`lightning_fire.d56.h15`); it is no wildfire front and no home.
- The `.y1` windows of matrix.json contain a long skip of 335 days. It now runs in slices of a standard day
  with the place graphs refreshed at each midnight (`Engine::long_skip`), and the links daily and the due act effects
  run day by day in it, so their events and state can move apart from the changes of the stored form; `.y1000` starts
  from the `.y1` state and can move with them. The people of a site out of focus also carry other clocks now:
  `plan.busy_until`, the anchors of their needs and the agenda go along with every advance, not only with a fold
  (`daily::pass_off_screen`), so any key whose window has a Background or Statistical site with people moves, and so
  does one in which a war ends and soldiers are discharged. After a skip the NPCs of the home site act from its end on instead of acting the skipped hours out again.

## Integration v3 round 1 status (2026-12-24, chunk r1-species-profile)

- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 97 and 101; not built yet; only the mouth stays that of a human). The request was:
41. we-sim / we-body / we-world (follows from we-cosmos item 3): the people of a running world must take body mass and
    sexes from the `SpeciesProfile` of the world's biosphere. Today `WorldState::add_person_at` only stores
    `PersonInit.species`; it builds the body with `we_body::profile::make_profile`, which takes no species, and draws a
    missing sex evenly between Female and Male. So `mass_kg` never reaches a person, and `sex_system` reaches only the head of
    the genesis household (we-world `genesis::genesis_sex`). The other places that choose a sex without the species are:
    - the genesis roster (we-world `Roster::members`: heads, partners, children, elders);
    - the kin of the genesis home: `we_society::household::person_sex` (the relation word, else an even draw between two
      sexes) fills `KnownPerson.sex` in the society engine, and we-world `genesis::populate` copies it;
    - `vital::births`;
    - `guests::materialize` (deleted 2026-12-29, never reached by a running world): Resident and Courier draw one of two sexes, Muster takes the sex of the `MusterCard`, which
      `we_society::muster` picks from the levy rule of the culture pack.
    The three guest branches also leave `PersonInit.species` empty, so in a world led by a native species these people have
    no species at all. They must take the species of their settlement; `SiteState` does not record one yet.
    Wanted: look the profile up in `WorldOracles.model` by the person's species, and take mass and sex from it
    (`Life::genesis_body` / `young_body`, or a species argument of `make_profile`). `we_links::population::profile_of` also calls `make_profile`
    and must follow the same rule. Genesis reports the gap `world.genesis.species_body` for a native species until then.
    In the same change switch we-world `control::life_stage` from the human timing to that of the species (we-cosmos
    `timing_of`), and let speech, swimming, digging and the mouth of `dispatch::species_caps` follow the profile.
- CHANGED: `SAVE_FORMAT`, `WorldState.format` and `WorldState::restore` are gone. The one format number of a save is the
  `SNAPSHOT_FORMAT` of we-world (10 since this chunk; DECISIONS.md 41). Entries of other chunks that give a `SAVE_FORMAT`
  tell the state before this.

## Integration v3 round 1 status (2026-12-25, chunk r1-family-state-world)

43. OPEN - we-sim / we-society / we-world (follows from spec-acts:ACTS-1, found by reading, not run): nothing in a generated world gives a person
    a digging tool or seed, so the staged field work (`land.plow`, `sow`, `plant`, and all that follows from them) runs only with items supplied
    from outside. `gear::CATALOG` has no plough, spade, hoe, stick, sickle, scythe or flail and no seed, `gear::MASS_KG` has none either, and
    `gear::materialize_items` makes only rows of the catalogue. The job items of the household pack (`sickle`, `hoe` in we-society
    `premodern.json`) are names in `belongings`, which no code turns into `econ.stock`. No craft recipe or trade makes a digging tool.
    Wanted: (a) catalogue rows with sourced masses for a digging tool first (plowing has no row for bare hands), then for the reaping tools
    and the flail, which only make the work faster; (b) seed as an item named as a crop of we-acts-material `land_crops.json` (`wheat`, `rye`, ...),
    with a mass; (c) a source that gives them to people (stock, kit or recipe), for example the job item of a farmer or ploughman.
    Test wanted: a we-world test in which a person plows and sows with a tool and seed the world gave him. It may move goldens. See the OPEN
    line under spec-acts:ACTS-1 in requests/we-world.md.

## r1-body-wiring status (2026-12-25)

Merged into main in 8161df5 (2026-12-26): item 29 c (REQ-SIM-29-30, the wound gap only), life:WB-07 and the we-sim part of
REQ-BODY-2 are RESOLVED. Items 29 b and 30 stay OPEN. The test result is in requests/we-body.md, same chunk.

- RESOLVED: item 29 c (wounds outside the schema): gap `sim.body.wound_row`, see requests/we-body.md.
  The gap comes from `DataGap::WoundRow` (`daily::wound_row_gap`), not from a new `BodyEvent`. Tests:
  `req_sim_29_an_unfit_wound_is_one_gap_of_the_world`, `req_sim_29_an_unfit_wound_of_a_creature_is_one_gap`
  (`src/tests_body_wiring.rs`) and we-world `an_unfit_wound_of_a_body_held_by_a_scene_is_a_gap_of_the_world`.
- RESOLVED: life:WB-07: `daily::age_body` ages each living person's body after its daily step, at each folded day and at
  the end of a fold (`daily::age_folded`; tests `wb07_*` in the same file and `body_age_tests` in `src/daily.rs`; DECISIONS.md 53).
  `daily::statistical_bodies` ages the people of Statistical sites at every local midnight, in a fold as in the slices
  of `advance_timed` (each of these midnights is a boundary of `next_boundary`, so the gaps of the ageing and those of
  the NPC turns are logged in time order), one step per day whatever the cut of the advance (tests
  `the_statistical_tier_does_not_depend_on_how_an_advance_is_cut`,
  `a_far_skip_ages_the_statistical_sites_to_its_last_day`,
  `the_statistical_tier_ages_to_the_last_day_before_a_death_and_reports_a_refusal`,
  `a_day_caught_up_later_makes_nobody_younger`). Goldens moved, see the list below.
- RESOLVED (REQ-BODY-2): roads are walked at the pace of the person (`oracles::WalkPace`,
  `WorldOracles::road_minutes`), no longer at `WALK_KMH`. `road_lead`, `role_road_minutes` and we-mind
  `DailyWorld::road_minutes` take the minute the person sets out: the road depends on the weather, and the world clock
  depends on how an advance is cut (tests `a_commute_reads_the_weather_of_its_own_minute`,
  `a_flight_reads_the_weather_of_its_own_minute`; on the scheduler's path in agents.rs
  `the_queue_reads_the_commute_at_the_personal_minute`, `commutes_in_changing_weather_are_step_size_independent`; in
  we-mind agency/queue.rs `the_road_is_read_at_the_departure_minute_of_each_turn`).
  Roads inside a building are walked on `Ground::Floor` (`MoveEnv::on_floor`, shared with scenes and fights).
  A commute, a flight, a "go to place" or a `go` over undecided open ground records the gap `env.mud_rain_mm` (rain
  without `mud_rain_mm`, subject `ROAD_MUD_ABOUT`) or `env.snow_cover` (older snow, subject `ROAD_SNOW_ABOUT`), both from
  `WorldOracles::road_ground_gaps` (tests `a_road_in_dry_frost_knows_that_its_snow_is_undecided`,
  `a_commute_records_the_undecided_mud_or_snow_once`, `a_flight_records_the_undecided_mud_or_snow_once`, we-world
  `a_walk_records_the_undecided_mud_and_snow`). A road that never leaves a building records none (`agents::road_outside`,
  test `only_a_commute_over_open_ground_tells_its_undecided_state`).
  Whoever cannot walk the road neither flees nor commutes (`action::cannot_walk`, DECISIONS.md 54, test
  `who_cannot_walk_neither_flees_nor_commutes`). A flight, a "go to place" or a commute over an unknown road takes 0
  minutes and records the gap `sim.action.road` once (test `a_walk_over_an_unknown_road_is_told_once`); `travel` is refused
  with `body.impossible` for who cannot walk and takes the walker's own pace (test
  `whoever_cannot_walk_does_not_travel`).
- DONE: `oracles::walk_minutes` climbs stairs links at `STAIR_RISE_PER_PACE` (0.2) of the level pace and
  gives no walking speed to a link that crosses water; the dry way to the shore is walked (tests
  `stairs_are_climbed_slower_than_a_floor_is_walked`, `the_way_to_the_shore_is_walked_and_water_is_not`; DECISIONS.md 55).
  OPEN, owner: the value 0.2 is unverified and the same up and down (`SpeedFn` does not know the direction). OPEN: wading
  or swimming across a water link at the body's own speed needs the depth and the crossing length on the link; until then
  the road is `RoadTime::Unknown`.
- DONE: `WorldOracles::bare_lux` carries the constant light of a bare world (`EngineConfig::bare_lux`), so
  scenes and roads lie in the same light (`sky::lux_at`; we-world test
  `the_light_of_a_bare_world_is_the_light_of_its_roads`). On a planet `sky::lux_under` is the full sky of w1 3.27 (sun,
  moons, stars, eclipses, flux, under cloud and fog) for scenes (`Engine::refresh_env`), roads and
  `GodView::sky_at` (tests `the_light_of_a_planet_is_its_full_sky_under_the_cloud_and_the_fog_of_the_hour`, we-world
  `the_light_of_a_planet_scene_is_the_light_of_its_roads`). `SkySample.lux_sky` is gone: `lux` is that light.
- DONE: `SimConfig.mud_rain_mm` (owner value, None by default; pending key `sim.mud_rain_mm`).
  OPEN: `WorldConfig.env.mud_rain_mm` of we-contracts is a second home of the value; nothing maps a `WorldConfig` to
  `EngineConfig` yet.
- DONE (cost): the commute lead is computed once per person and minute, and only when there is a shift
  (`Daily::lead`, test `a_decision_reads_its_commute_once`). Within one `run_npcs` call the slope of a site is read once
  and its outside environment once a minute for everybody, with the undecided ground from the same reading
  (`Daily::outside_at`, gaps by `oracles::road_gaps`, test `the_outside_of_a_site_is_read_once_a_minute`); a gap already
  told is not routed again. A single walk reads both once too (`agents::road_and_ground`, test
  `a_walk_reads_the_outside_once`). `action::cannot_walk` reads neither the weather nor the terrain slope for whose legs
  carry him: it decides from the body on level ground first (`action::level_ms`, test `the_weather_is_not_read_for_who_can_walk`). `Engine::schedule_leavers` walks in
  the outside point of the scene (`agents::road_lead_in`, we-world test
  `a_moment_reads_the_outside_once_for_all_who_may_leave`).
  OPEN, cost: the way home is routed again on a retry. Measure on a planet.
- Not touched: item 29 b (poison rows of the last scene) and item 30 (scene-time hazards) stay OPEN. Branch
  fix/r1-hazards-places changes the hazards code.

### Goldens this branch moved (blessed 2026-12-26)

Blessed in three runs with a reason per key (BLESS_LOG.md). Every reason was checked by throwaway runs that undo the named
causes: with them undone every key has the value of main at 5451e17. What the runs showed, where the list below (written from
the code before any run) says "may":
- `genesis` keys and `controlled_seed9`: cause 1 alone. `bare_s3_p40.d1`: cause 1 and the ageing.
- The pace of a road moves `after_30h` and the keys from `d30` on, no `d1`. The road gaps move no bare key and not `planet_s2_p8.d1`.
- The humidity of a scene moves `planet_s2_p8.d30`, `y1` and `y1000`, through a scene that opens on its own, and `fight_seed12`.
- `fight_seed12` also moves by the fight speeds and by the healing of a wound (we-fight `kernel::actor_of` reads `Wound.healed`),
  which the list does not name. The ageing and DECISIONS.md 59 do not move it. `fight_scene_events` stays 170.

| test | golden | keys that change |
|---|---|---|
| `tests/golden_matrix.rs::golden_matrix` | matrix.json | all 18: `bare_s3_p40`, `planet_s1_p8`, `planet_s2_p8`, `planet_s12_p8` |
| `tests/genesis_full.rs::full_genesis_builds_a_home_in_a_country_and_is_deterministic` | genesis.json | `genesis`, `after_30h` |
| `tests/stage_env.rs::scene_goldens` | scenes.json | `fight_seed12`, `controlled_seed9`; `fight_scene_events` may |

Causes:
1. Every fingerprint, the `genesis` ones included: `SNAPSHOT_FORMAT` 13 -> 14 (we-world engine.rs, humidity as a share).
   If another branch takes 14 first, this change takes the next free number at the merge. The number is the
   `format` field of the snapshot, and the fingerprint is the hash of the snapshot. The new serialized field
   `SimConfig.mud_rain_mm` (inside `EngineConfig`) does the same.
2. `d1`, `d30`, `y1`, `y1000` and `after_30h`: life:WB-07. `daily::age_body` runs at every local-day boundary and
   rewrites the age, height, body water, effort and `phys` of every living resident no scene holds; a child also gains
   mass. The bodies are in the snapshot. No seed escapes it. In `y1000` everybody dies in the skip; the skip ages each
   body to the scheduled death before it settles the deaths, so the dead keep the body of their age at death; someone who
   dies in the tail after the fold keeps the body of the last local day before the death (tests
   `nobody_ages_past_the_death_inside_skipped_days`,
   `a_child_who_dies_inside_a_fold_leaves_the_body_of_its_death_whatever_the_split` in `src/daily.rs`).
   The commute minutes of NPCs change too (`WalkPace`), and a world where an NPC walks a road in the rain or in frost holds
   the extra gap `env.mud_rain_mm` or `env.snow_cover` in its snapshot; walks over unknown roads add one gap
   `sim.action.road`. Planet worlds see the snowpack of the site: the
   surface, the footing and the minutes of a road follow it, and a snow gap it decides disappears. The roads of a bare world
   read `bare_lux` (no change at its 10 000 lx). Planet worlds may also move because daily and road light follows the full
   sky with fog and moons, and because the trace of snow in a rain no longer lies (DECISIONS.md 57). `HazardState` has the
   new saved field `snow_unseen_mm` (DECISIONS.md 56), so snapshots of worlds with stepped hazards change, and a planet
   world founded in frost keeps the gap `env.snow_cover` until a thaw has taken what may have lain there.
   Bodies of Statistical sites grow in daily steps (they differ in the last bits).
3. scenes.json: spent effort slows a mover once (DECISIONS.md 59), and a tourniquet of the fight ties one limb and no
   longer dresses or stops the other wounds; both may move the fights. The air of a scene body has its real humidity (it
   was read as saturated), and the speeds of the cast and of the fight follow the ground, the light and the load (requests/we-world.md, `load_speeds`, `fight_ground`).
   Any lying snow is Poor footing, a newcomer brings his sleep, pain and needs, and an outdoor scene in frost records the gap
   `env.snow_cover` where the snowpack of the site is unknown. The classes of `SimEvent::Weather` and the snow and rain facts
   of free acts may move with the one rule for wetting rain. The fight speeds follow the body (`SceneActor.mover`), a
   current sweeps only who has lost his footing (DECISIONS.md 58) and carries the way it flows, and a refused free act has
   its reason in the view.

What had to hold before the bless, and did:
- Cause 1 is the only one that reaches the `genesis` keys: nobody is aged or stepped before the first advance. Check it
  before the bless: a throwaway local run with `SNAPSHOT_FORMAT` set back to main's number (13) and
  `SimConfig.mud_rain_mm` marked `#[serde(skip)]` must give main's values, the `genesis` keys of matrix.json and
  genesis.json in the tree (main at 5451e17). If main has blessed again since, use its number and its golden files. Do
  not commit that run.
- `planet_s1_p8.genesis` and `genesis` of genesis.json are the same world and stay equal to each other. `year`, `seed`,
  `persons` and `subdiv` of genesis.json do not change.
- The three tests assert determinism, window events and the course of the fight before `check_golden`. A failure there
  is a bug. The save-and-reopen check of the genesis test comes after `check_golden`, so it runs only once that golden
  is blessed.
- `tests/golden_log.rs` passes.

## r1-space-place-graph status (2026-12-25)

- RESOLVED (merge 0b40d43): item 35 (REQ-WORLD-5, and the places of stubs:S12) - one `Address` in we-contracts, and
  `WorldOracles::place_graph(site)` reads the graph we-world derives. `hazards::local_day` puts people at their place of the
  whereabouts registry, outdoor places included (DECISIONS.md 63); on a day nobody steps them (a Background
  site, a folded or missed day), who is not held by a scene is at his home. The graph is not stored in `WorldState`: we-world
  derives it at each `refresh_places` and saves the graphs in use in its snapshot when they are not those of the state
  (`Snapshot::places`).
- OPEN: item 27, the door overlays of `WorldState.marks.doors`, was not touched.
- RESOLVED (merge 0b40d43): outdoor occupations (workplace Field, Water, Road, Wild) have an open place as
  their workplace in the site graph (we-world `places::work_kind`, test `an_outdoor_occupation_is_practised_in_the_open`, which
  checks the graph and no exposure; DECISIONS.md 63). The daily hazard pass meets the workers there: next line.
- RESOLVED (merge 12f998f; space-place-graph#0, #16, stubs:S12; DECISIONS.md 65): a hazard meets each person
  where he was at the start of the event. The whereabouts registry saves the movements of everybody (its trail), and a site
  forgets those of its people after its daily pass. House fires have a minute of their own, the shelter of a cataclysm is
  weighted by time. Tests: `a_storm_of_the_afternoon_meets_people_where_they_were_then` (through `daily::advance`),
  `a_house_fire_meets_people_at_its_own_minute`, `a_cataclysm_shelters_for_the_hours_under_a_roof`.
- RESOLVED (merge 12f998f; space-place-graph#4): `sim.hazards.no_place` is one gap per person and site, in
  all three hazard passes and in the yearly step; a traveller between two sites is none. Test: `s12_each_lost_person_is_one_gap`.
- OPEN: a walk of an NPC is one `Effect::Move` at its end, so a hazard meets who is walking at the place he set out from.
- RESOLVED (merge 0b40d43): `cataclysm_day` shelters who stands in an indoor place of the site, not who has a home, with the same
  rule for a day nobody steps them; a person in no known place is the gap `sim.hazards.no_place` in both hazard passes and
  in the house fires.
- RESOLVED (merge 0b40d43): `wide::house_fires` rolls a death only for a resident who is inside his burning home; an unknown place is
  the gap `sim.hazards.no_place`.
- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 63; not built yet): everybody inside a burning home is rolled, guests too.
- RESOLVED (merge 0b40d43): days caught up after a site leaves the Statistical tier find its people at home in all three hazard
  passes: `stand_of` reads the registry only for a day its people were stepped through (`DayMode::Watched`; tests
  `s12_a_day_caught_up_later_finds_people_at_home`, `s12_the_people_of_folded_days_are_at_home`).
- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 102; not built yet): soldiers in service stand in the camp, on Active sites too. Test:
  `a_soldier_stands_in_the_camp_and_not_in_his_burning_home`.
- `SNAPSHOT_FORMAT` is 16 here; if another branch takes 16 first, the later merge takes the next free number.
- OPEN: `HazardLedger.fled` is never cleared, so a second flight from the own home of the same person is not told.
- OPEN (requests/we-space.md 7, 8; DECISIONS.md 62): `item_act` (ports.rs) moves a thing without asking `Body::hold_limits`, so
  anybody can pick up any mass; the judge only counts free hands (`gear::hands_free`), not for take_off and not for the
  receiver of a hand_over. put, throw, hide_item, put_on, take_off, search and stow have no `duration_key`, so they take no time.
  Wanted: the hold and load check in `item_act`, the seconds of these verbs from `we_body::timing::item_seconds`, and a
  `LocalExecutor` test in which a too heavy thing is refused.
- RESOLVED (merge 12f998f; space-place-graph#33; DECISIONS.md 69): the verbs with a `duration_key` (stand, strike, drag_out, dive, bandage, tourniquet,
  the door verbs, take, pick_up, hand_over, draw) take the seconds of the actor's own body (`action::person_seconds`, w1 3.7.5), a
  draw those of the slot the thing is in. The table `action::duration_s` is deleted. Tests: `action::duration_tests`.

### Goldens this chunk moves

Against the goldens of main. The goldens of this branch were re-derived in 0fd7e41 (BLESS_LOG.md) and cover all that is
above except the outdoor workplaces, which came later and were blessed on their own:

- RESOLVED (blessed 2026-12-26, a reason per key in BLESS_LOG.md): the outdoor workplaces move 8 keys of matrix.json: `planet_s1_p8` and `planet_s2_p8` `d30`, `y1`,
  `y1000`, and `planet_s12_p8` `d30`, `y1`. genesis.json, scenes.json and the other 10 keys keep the values of 0fd7e41. With
  `places::work_kind` always `Work` (a throwaway run, undone) all keys have the values of 0fd7e41; with the new kinds but the
  area and link of a building they have the blessed values, so only the kind of the workplaces moves them.

| golden | keys | why |
|---|---|---|
| matrix.json | all 18, the `genesis` keys and `bare_s3_p40` included | the snapshot, below |
| genesis.json | `genesis`, `after_30h` | the same |
| scenes.json | `fight_seed12`, `controlled_seed9` | the same |
| matrix.json | `d1`, `d30`, `y1`, `y1000` of the planet worlds | also the hazard step, below |
| genesis.json | `after_30h` | also the hazard step |
| matrix.json | the 8 keys above | outdoor workplaces (after 0fd7e41): the kind of `work.*`, so which workplaces the hazard step damages and burns |
| scenes.json | `fight_seed12`, `controlled_seed9` | also if a timed hand act is in them: it now takes `caps.fine` |

- `SNAPSHOT_FORMAT` goes 15 -> 16 (we-world engine.rs). It is part of the snapshot bytes, so every snapshot fingerprint moves.
  Where the snapshot holds place graphs, their places have a `key` and a typed `address` and no made-up `name`.
- The hazard step reads every place of the site graph, no longer only the homes: the street, the market, the water and the
  workplaces take damage, are drawn by slides, and the workplaces also by lightning. On Active sites people are harmed and sheltered where
  they stand, in long skips and on folded and missed days at home.
  A person in no known place adds the gap `sim.hazards.no_place`. `planet_s1_p8.d30` and `y1` are the likeliest to move: that
  world has hazard events and damaged places in its first month. `y1000` starts from the state of `y1`.
- House fires no longer kill or frighten residents who are not inside the burning home, and may add the gap `sim.hazards.no_place`. This
  moves a key only if a house fire falls in its run. The chance of a fire needs the sun of a planet model
  (`wide::fire_p_day`), so the bare world has no house fires.
- The snapshot (format and `places`) is the only known cause for the `genesis` keys and `bare_s3_p40`.
  The place ids still come from the same key texts, a saved
  address keeps its JSON form, and the bare world has no planet model, so its hazard step stops at a gap as before. If one of
  these moves for another reason, it is a regression.
- `Percept.dist_m` and `Percept.place` are saved inside an open scene. They are the other reason for format 16.

## Integration v3 round 2, polity (merge 12f998f)

- RESOLVED (DECISIONS.md 67; society-port-planet#2, #16, far-skip-rollup#15): `PolityOracle::facts`, `site_guard` and `site_polity` return
  a `Result` with the reason (`PolityUnavailable`), and the gaps name it. `sim.polity.unavailable` has the first year without facts,
  `sim.polity.years_unavailable` the range when the facts are back or another reason or country begins a new loss; `SiteState.polity_lost` holds an open loss. The casualties of a year without
  facts are kept on purpose: the daily pipeline has them too. Tests: `polity::tests::{years_without_facts_are_one_range_with_their_reason,
  a_fault_of_the_society_is_named_in_the_gap, unknown_guards_are_a_gap}`.

## Integration v3 round 2, daily pipeline (merge 12f998f; DECISIONS.md 66)

- RESOLVED (far-skip-rollup#40): a shift that began before the person decided for itself (`PlanExt.acts_from`) is not judged. Test:
  `work::tests::a_shift_that_began_before_the_focus_is_not_judged`.
- RESOLVED (last review of this branch): a shift that began in custody is not judged, whoever drives the prisoner, and earns no wage; the
  record of a captive keeps the end of the custody (`Captive.until`), so a release just past midnight does not wipe the day of the arrest; of
  two cases against one prisoner the last to end frees him. Tests: `work::tests::{a_prisoner_is_not_absent_from_work,
  an_arrest_after_the_start_of_the_shift_leaves_the_day_judged, a_release_before_the_attendance_leaves_the_last_day_of_custody_out,
  a_release_past_midnight_leaves_the_day_of_the_arrest_judged, a_prisoner_draws_no_wage_for_the_days_in_custody}`, `law::tests::a_prisoner_of_two_cases_is_freed_by_the_last_to_end`.
- RESOLVED (far-skip-rollup#22): no off-screen talks at minutes lived on screen. Test:
  `contacts::tests::the_hours_lived_on_screen_have_no_second_talks`.
- RESOLVED (far-skip-rollup#0): the population of a settlement is the count of its year (`PolityOracle::site_people`), read before the
  muster. Tests: `daily::fold_tests::{a_settlement_has_the_people_of_its_year, the_people_of_a_year_do_not_depend_on_the_skip}`.
- RESOLVED (dead-won#1): sleep is read on the clock of the body (`Person::body_min`) in scenes and next door. Tests: we-links
  `the_sleep_phase_does_not_count_the_days_of_a_fold`, we-world `a_neighbour_is_awake_by_the_clock_of_the_moment`.
- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 92; not built yet) - we-sim (known limits of DECISIONS 66; found by reading, not run): the day a skip begins in runs the economy of a whole off-screen
  day on top of the part lived on screen, and a day that begins off screen and ends in focus has no talks for its first part.
- MENDED IN CODE (28 Dec 2026, fix/r11-links, DECISIONS 92; not built yet; `work::withhold`, `NoWork::Custody`) - we-sim / we-mind (known limit of DECISIONS 66; found by reading, not run): a prisoner of a site out of focus lives the ordinary
  background day (`agency::background::background_day`): the row says he worked, the skill of his job is used and grows, and he buys his food
  from his own purse. Needed: `BackgroundCtx` says that he is in custody, and such a day has no work and no shopping. The wage is right already.
- Goldens that move: every fingerprint (`acts_from`, `SNAPSHOT_FORMAT` 17); the planet worlds also by the people of their
  settlements; windows with a skip also by the attendance and the talks of the days at its ends; windows with a prisoner also by his
  attendance on an Active site, his paydays at every level of detail but Statistical, and the case that frees him.
