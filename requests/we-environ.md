# Requests from we-environ

## 1. we-contracts: WaterAt hours for the window gap (s09 3.16)
The spec says a water-temperature window gap carries hours_needed = ceil(3 rho c h / (K_min 3600)).
`WaterAt` has only `temp_gap: Option<CodeKey>`. Please add
`#[serde(default, skip_serializing_if = "Option::is_none")] pub temp_hours_needed: Option<u32>` to `WaterAt`.
Until then we-environ exposes `water::temp_gap_hours(&Hydro, Option<&WaterTempState>, &ChannelLaw) -> Option<TempGapHours>`
(code, hours_needed, hours_left), which upper layers call next to `water_at`.

## 2. Spec / DECISIONS: materials table row count (s09 3.19)
s09 3.19 says 90 materials with 26 wood_* species rows. The reference data file
(books/ryu-an/engine/sim/space/data/materials.json) has 87 rows and 25 wood_* rows, and the embedded
crates/we-environ/data/materials.json has the same rows with the same cells, plus the property keys added for the
contact laws (DECISIONS 70). No rows were dropped. Please either
correct the spec count to 87/25 or record that in DECISIONS.md. The crate now asserts exactly 87/25, in build.rs
(validation at build time) and in the tests (`materials::MATERIAL_ROWS`, `WOOD_SPECIES_ROWS`).

## 3. Root Cargo.toml: workspace dependency blake2
we-environ no longer uses blake2 (the Python-parity terrain layout and pyhash.rs were removed per DECISIONS #3).
If no other crate uses it, it can be dropped from [workspace.dependencies].

## Integration round 1 status (2026-12-20)

- OPEN: items 1-3 - not done (`blake2` is still a workspace dependency: we-core uses it).

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `WaterAt.temp_hours_needed: Option<u32>`, filled by `water_at` (test assertion added).
- RESOLVED: item 3 - no action needed: blake2 is a workspace dependency already used by we-core.
- RESOLVED: workspace constants - `DOMAINS` is `&[Domain]` and `KIND_AUDIENCES` exists.
- OPEN: item 2 (materials row count 87 vs 25) is a DECISIONS question for the owner.

## Integration round 3 status (2026-12-20)

- No item of this file was resolved in round 3; the OPEN items of round 2 stand.

## Owner decision (2026-12-20)
- RESOLVED by DECISIONS.md item 16.

## Integration v3 round 1 status (2026-12-25, chunk r1-fight-ports)

- RESOLVED: `WaterAt.flow_to` is optional: without a direction from the hydrology `water_at` leaves it None and no longer invents north.
- OPEN: `Hydro::from_sample` has no flow direction, because the we-planet `Sample` gives no downstream bearing of the river. A real direction
  needs that field.
