# Requests from we-hazards (integration v2 fixer)

1. we-links (`src/hazards.rs` `port_at`, line ~321): `burning` is read as `l.burning.contains_key(&s.place)`.
   we-hazards now drops a burnt-out row at the end of the day its fire ended (`daily`), but inside that day a row
   whose fire is already out is still listed. Use the fire's end like the scene fire layer does:
   `l.burning.get(&s.place).is_some_and(|b| b.burning_at(w.0))` (spec-body-env:SPEC5-02).
2. we-sim (`src/hazards.rs`): the lightning roof-strike scale mismatch (stubs:S7) is now handled inside we-hazards:
   a roof strike rolled for the settlement disc lands on a given modelled building only with probability
   `ROOF_COLLECT_KM2 / (pi settle_km^2)` (`local::consequence::roof_strike`), so a modelled house burns at
   `flash * ROOF_COLLECT_KM2 * LCC_SHARE` whatever disc is passed. `sim_footprint_km(residents)` (life:WB-05)
   is no longer needed for the strike rate; the owner may return to the whole-settlement disc `settle_km(pop)` if the
   wildfire reach and ignition distance should use the real settlement size.
3. we-sim / we-links + we-hazards API (spec-body-env:SPEC5-05, s10 9.8 "fragility curves per building class"):
   `PlaceInfo` has no building class. Proposed: `PlaceInfo.class: BuildingClass` (`#[serde(default)]` = Timber) with
   a per-class (median gust, beta) table in `HazardParams` (Timber = the current 132 mph / 0.07) and the class's
   `RoofClass` for ash collapse. Adding the field breaks the struct literals in we-sim/src/hazards.rs:129 and
   we-links/src/hazards.rs:242, so it needs the coordinator's go-ahead and both callers updated in one change.
4. we-sky (life:WB-06): the storm that collapsed 18 of 79 homes in k200 was a 30.9 m/s sustained wind with a rain gust
   factor of 1.8 (`weather/engine.rs:1008`, speed*(1.45+0.35)), i.e. a 55.6 m/s gust 11 days into the run. Please
   check the frequency of such winds and the gust factor against reanalysis return periods; the we-hazards wind
   fragility (median 132 mph = EF FR12 "most walls collapsed") gives ~0.2 collapse at that gust by design.
5. Spec owner (s10 3.10 / 9.4): record as [NEW] (a) the roof-strike thinning above with
   `ROOF_COLLECT_KM2 = 4.65e-4 km2` (IEC 62305-2 Annex A collection area of a 10x7x4 m house, location factor 0.5,
   [unverified]); (b) `burning` lists only places on fire: a fire that is out by the end of its day is dropped and the
   place may catch fire again (the old no-relight behaviour had no spec rule); (c) expected lethality of outdoor slides
   reads `HazardParams.burial_death` like the harm roll.
