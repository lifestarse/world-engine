# Requests from we-hazards (integration v2 fixer)

1. RESOLVED (merge 105d71a; spec-body-env:SPEC5-02) - we-links read `burning` as row presence, so a fire already out was still listed
   until `daily` dropped its row at the end of the day. we-hazards now has `burning_at(ledger, place, at)`, and
   `place_fires(ledger, at)` lists only fires still burning at `at`. The `hazard.at` port, the world query
   `place_fires(&World, site, at)` and the scene fire layer (`fire::acts::hazard_fires`) use them, and
   we-sim `action::shelter_of` (read by `flee_target` and by `way_home`, the way back) uses `burning_at` too, so nobody
   runs or walks into a burning home. `at` is a ledger minute, never the world minute: both crates take it from
   `we_sim::state::SiteState::ledger_minute`.
   Tests: we-links `a_fire_that_is_out_is_not_burning_on_the_same_day`,
   `fire::acts::tests::hazard_fires_are_read_on_the_ledger_clock_of_the_site`; we-sim
   `nobody_flees_into_a_ruined_or_burning_home`.
2. RESOLVED (merge 105d71a; stubs:S7, life:WB-05) - the simulated footprint `sim_footprint_km(residents)` stays as the disc of the
   stepper; there is no return to the whole-settlement disc. The roof-strike thinning (`local::consequence::roof_strike`)
   works together with it: a strike lands on a given modelled building with probability `ROOF_COLLECT_KM2 / (pi settle_km^2)`
   (at most 1 / buildings), which divides by the same disc that the strike roll of `step_day` multiplies by. So below that
   cap, and while a strike in one hour is unlikely, a modelled house burns at about `flash * ROOF_COLLECT_KM2 * LCC_SHARE`
   whatever disc is passed, as long as the roll and the thinning get the same one: never change only one of them. The
   footprint decides how many strikes are rolled, and also the wildfire reach and nearest ignition distance. Recorded in
   DECISIONS 29.
   Test: we-sim `wb05_roof_strikes_are_rolled_for_the_simulated_footprint`.
3. RESOLVED (merge 105d71a; spec-body-env:SPEC5-05, s10 9.8) - `PlaceInfo` has `class: BuildingClass` and `roof: RoofClass` (both required:
   a graph without them is rejected). The class sets the quake intensity shift, the wind curve and the ember factor, the roof the ash
   collapse. The curves are methods of `BuildingClass`, not a table in `HazardParams` as first proposed. we-sim
   (`hazards::building_class`) fills both from the s09 3.2 materials, and the we-links scene uses the same function.
   Numbers and tests in DECISIONS 29 (owner to confirm).
4. we-sky (life:WB-06): the storm that collapsed 18 of 79 homes in k200 was a 30.9 m/s sustained wind with a rain gust
   factor of 1.8 (`we-sky/src/weather/engine/hours_and_summaries.rs:66`, speed*(1.45+0.35)), i.e. a 55.6 m/s gust 11 days into the run. Please
   check the frequency of such winds and the gust factor against reanalysis return periods. By design the we-hazards
   wind fragility depends on the building class (`BuildingClass::wind_curve`, DECISIONS 29): at that gust (about 124 mph)
   a timber house (median 132 mph = EF FR12 "exterior walls collapsed") collapses with chance ~0.2, an earthen one
   (median 110 mph) ~0.89, a masonry one (median 152 mph = "most walls collapsed") ~0.02, a concrete one ~0. The 18 of
   79 (~0.23) was rolled with the timber curve for every home. Pre-industrial houses in dry non-forest climates are
   adobe, and in cold ones turf (both earthen), so the same storm would now take about nine in ten of them: judge the
   wind frequency against that loss, not against ~20 %.
5. Spec owner (s10 3.10 / 9.4), to record as [NEW]:
   (a) RESOLVED: the roof-strike thinning with `ROOF_COLLECT_KM2 = 4.65e-4 km2` (IEC 62305-2 Annex A collection area of a
   10x7x4 m house, location factor 0.5, [unverified]) is in DECISIONS 29 (owner to confirm).
   (b) OPEN: `burning` lists only places on fire: a fire that is out by the end of its day is dropped and the place may
   catch fire again (the old no-relight behaviour had no spec rule). s10 6.1 now has `burning_at` and `place_fires(ledger,
   at)`, but the relight rule itself is not recorded.
   (c) RESOLVED: the expected lethality of outdoor slides reads `HazardParams.burial_death`, like the harm roll; it is in
   DECISIONS 29, "Hazard fear outside scenes" (owner to confirm). Test: we-hazards `burial_death_param_drives_harm_and_threat`.
6. PARTLY RESOLVED (merge 105d71a): `hazards.grain_demand_elasticity`. `HazardParams::from_config` had no caller, so every
   world computed the drought price factor with the default. The key is now `SimConfig.hazards` (we-sim), read by `hazards::local_day`; a
   value that is not finite, not negative, or closer to zero than -0.01 is refused by the engine configuration
   (we-world), and in the daily pass it is the gap `sim.hazards.config`. The unread copy in `LinkConfig` is gone.
   `WorldConfig.hazards` (we-contracts) has the same type but the engine does not read it (no crate outside we-contracts
   builds a `WorldConfig`): the live key is `SimConfig.hazards`. The rule itself is written once, in
   `HazardsConfig::validate` (we-contracts), which both `WorldConfig::validate` and `HazardParams::from_config` call.
   Test: we-sim `the_configured_elasticity_prices_a_drought`.
   OPEN: the factor is only stored in the hazard ledger and logged. Food prices come from we-mind
   `person::money::unit_price` / `meal_price`, shares of the reference income, so no purchase costs more in a drought
   (requests/we-sim.md 39).
   OPEN, owner: s10 3.10 gives a default of -0.3, but w2 originally gave the key none (missing = feature off with a gap).
   The engine follows s10, and w2 3.6 and w2 "Config parameters" now record -0.3 without a gap as a provisional exception
   (DECISIONS 29). Please confirm -0.3, or ask for the original w2 behaviour. While unset, the key is listed by
   `we config --pending` as `sim.hazards.grain_demand_elasticity` (we-world `EngineConfig::pending`).
7. RESOLVED (merge 12f998f; NEW:wildfire-rate, DECISIONS.md 65): lightning lit eight fires near every town in each
   dry thunder hour, because s10 3.5 took the flame probability (1 for all dry fuel) as the chance of a fire. The chance is now
   that of a fire that spreads (`lightning_fire_p`), a fire is told once, when its smoke is first seen, and thunder only when it struck
   somebody. Tests: `lightning_fires_of_a_temperate_year_are_few`, `a_far_fire_is_told_when_its_smoke_is_seen`, we-sim
   `a_season_of_storms_is_not_a_rumour_a_day`.
   OPEN, owner: check `LCC_SPREAD_SHARE = 0.003` and the US figures behind it (quoted from memory, [unverified]).
   OPEN: in timber a fire may burn for a season (100 h fuels dry for weeks), so fronts may still reach a taiga town too often.
8. OPEN - we-hazards / we-sim / we-world (known limit of DECISIONS 65, older than that entry; found by reading, not run): who is held by a scene
   at local midnight is left out for all hazards of the day (`PersonInfo.in_scene` in `local::consequence::apply`; `roll_cataclysm` of we-sim has
   the same filter). A storm at 14:00 does not reach whoever comes into a scene at 22:00 that is still open at midnight, and the scene settles
   only events from its own start on (we-links `hazards::harm_step`). Needed: the state keeps since when a scene holds a person
   (`Person.scene_held` has only the id), the daily pass leaves him out only for events from then on, judges the earlier ones by his trail and
   writes the harm into the open scene's copy of him, and the cataclysm roll takes the part of the day before the scene. s10 3.10 has to say so
   too. With a test of a storm before and one after the start of a scene that is open at midnight.
