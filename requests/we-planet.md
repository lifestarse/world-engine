# Requests from we-planet (wave 1)

No upstream API change is required: the crate builds against we-core as it is.

Notes for the architecture / downstream crates (no action needed from we-core):

1. **Amendment 12.4 implemented.** `PlanetOverrides` has `star_luminosity` (Lsun), `star_radius` (Rsun)
   and `star_teff` (K). With a subset given, the missing ones follow from L = R^2 (Teff/5772)^4
   (radius and Teff without L now derive L too; previously the model luminosity was kept).
   we-cosmos should always pass all three from `we_astro::stars`.
2. **[NEW] `PlanetOverrides::tidally_locked: Option<bool>`** so we-cosmos can pass the lock state judged
   by `we_sky::build_system` (12.5). `Some(true)` forces synchronous rotation (rotation = year*24 h,
   obliquity 0 unless overridden, no sampled moons); `Some(false)` forbids locking.
3. **Explicit moons that cannot exist are an error** (s03 7.7): `PlanetError::ImpossibleMoon`. we-cosmos
   must pass only moons that survive the sky fate judge, inside 1.05 Roche .. 0.45 Hill radii.
4. **C4**: all "per year" rates (lock time, km3/yr discharge, KM3Y_TO_M3S) use `JULIAN_YEAR_S`.
5. **MODEL_VERSION = 5** (5: perihelion, lapse rate and heat capacity from the planet, DECISIONS.md 79; before 3 (7.3 fix: closed basins below sea level keep their elevation; monthly
   climatology, NPP, soil and endorheic columns; 4: pass-3 review fixes, see item 9).
6. ARCHITECTURE.md section 3 could list the [NEW] columns of `Columns` (`t_month_c`, `precip_share`,
   `npp_g_m2_y`, `soil_texture`, `soil_depth_m`, `endorheic`) and the renamed solstice columns
   (`t_north_summer_c` = Python `t_jul_c`, `t_south_summer_c` = Python `t_jan_c`, s03 7.5).
7. The workspace `libm` dependency triggers an "unused workspace dependency" warning (it is used only via
   we-core); harmless.
8. **s03 8.12 (pass 2).** `generate` now runs `Planet::validate` in debug builds and panics on a violation. The
   crate feature `debug-validate` (on by default) controls this; a downstream crate can turn it off with
   `default-features = false`. Release builds never run the check. Plausibility rules (rule 2, bulk density
   2500..=14000 kg/m3) are still reported by `validate()` but are not asserted, because accepted overrides
   (mass 0.01; mass 20 with cmf 0.9; water_fraction near 0.5 with a small cmf) lie outside them
   (`Violation::is_plausibility`). Every corner of the override ranges and a 240-planet fuzz now generate.
9. **Pass-3 review fixes (behaviour).**
   - Obliquity above 90 degrees uses the effective tilt `180 - obliquity` for the insolation tables and
     the migrating ITCZ (`climate::effective_obliquity_deg`), matching we-sky's mapping (12.5). A
     Venus-like 177-degree planet now has the climate of a 3-degree one.
   - Monthly temperature anomalies are taken against the mean of the distance-weighted months of each
     latitude row, so the 12 months average to `t_mean_c` for any eccentricity.
   - Ice (3.16), boiling ground (3.13) and `validate` rules 7-9 use the warmest of the solstices and the
     twelve months (s03 8.5 "warmest month"): a glacier never has a month at or above 5 C.
   - `Planet::clone` keeps the channel law of the planet's own year (it used the Earth year).
10. **API change: `Planet::to_full_bytes() -> Result<Vec<u8>, PlanetError>`** (new variant
   `PlanetError::Encode`). It used to return an empty Vec on a canonicalisation failure. No other crate calls it
   today.
11. **Request: a workspace `ron` dependency** (s03 8.4 names `data/planet/biomes.ron` and
   `data/planet/resources.ron`). Until then the tables are embedded JSON with the same content
   (`crates/we-planet/data/biomes.json`, `resources.json`), parsed with `serde_json` and
   `deny_unknown_fields`, validated once on first use (`tables::{biomes, resources}`). Switching to RON is a
   file rename plus a parser swap.
12. **s03 3.1 normal deviates**: one-uniform inverse CDF of we-core instead of two-uniform Box-Muller
   (DECISIONS item 3); documented in `rng.rs`.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 7 - the unused workspace `libm` warning is gone.
- OPEN: items 6, 11 (docs, a workspace `ron` dependency) - not done. The other items are notes.

## Integration round 2 status (2026-12-20)

- NOTE: nothing new needed upstream this round; items 6, 11 (ARCH columns, ron dependency) stay open.

## Integration round 3 status (2026-12-20)

- NOTE: item 7 - `libm` is used by we-core; no change. Items 6 and 11 stay open.

## Integration fixer (integration 2, attempt 1)

- RESOLVED (we-planet side of we-cosmos request 8): **[NEW] API** `Planet::plate_eulers() -> &[[f64; 3]]`,
  `Planet::plate_euler(plate) -> Option<[f64; 3]>` (rad/yr) and `Planet::volcanoes() -> Vec<Volcano>`
  (`Volcano { cell, kind: VolcanoKind::{Caldera, Shield}, strength }`, strongest first). The Euler vectors
  are the poles `make_relief` classified the boundary column from (the draws are factored into one
  function, replayed from the "relief" stream on first use, so `PlanetData`, the fingerprint and every
  generated value are unchanged), scaled by `PLATE_POLE_DEG_MYR = 0.12` [unverified] (0.12..1.2 deg/Myr).
  Thresholds `VOLCANO_LISTED = 0.5`, `VOLCANO_CALDERA = 0.9` [unverified] equal the ones we-cosmos uses.
  `Relief` gains a `poles` field. Tests: `plate_euler_is_the_relief_models_pole`,
  `plate_euler_reproduces_the_boundary_column`, `plate_euler_without_tectonics_and_after_reload`,
  `volcano_list_follows_the_column`.
- DONE 2026-12-28 (DECISIONS.md 79). REQUEST to we-cosmos: in `assembly.rs` `cataclysm_planet`, use `p.plate_euler(..)` instead of
  `plate_euler(seed, planet_id, plate)` / `PLATE_DOMAIN`, and `p.volcanoes()` instead of the column scan
  (then truncate to `MAX_VOLCANOES`). This changes cataclysm boundary rates, so the related goldens need
  re-blessing with a BLESS_LOG.md entry, and a DECISIONS.md note.
- OPEN: item 6 (ARCHITECTURE.md column list) - ARCHITECTURE.md is outside this crate's edit scope.

## Integration v3 coordinator round 1 status (chunk r1-docs-decisions)

- RESOLVED: item 6 - ARCHITECTURE.md section 3.1 lists every field of `Columns`, the [NEW] columns
  (`t_month_c`, `precip_share`, `npp_g_m2_y`, `soil_texture`, `soil_depth_m`, `endorheic`) and the renamed
  solstice columns. Test `tests::architecture_lists_every_column` compares that list with the serialized
  `Columns` fields, so the document cannot drift from the struct.
