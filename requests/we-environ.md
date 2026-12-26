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
contact laws (DECISIONS 70), so it is no longer that file byte for byte. No rows were dropped. Please either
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

## Numbers missing for the contact laws (2026-12-26, chunk r3-contact, DECISIONS 70)

The contact law (`we_environ::contact`) names each of these in `not_known` when it needs one, except where a line says
otherwise. Where a cell or the law uses something else instead, the line says so. The plain key is the number of the dry thing: a
value measured on fresh hide or green grass belongs in the `_wet` key. A number needs a source that was opened, not a figure from memory.

- OPEN: `flake_force` of limestone, sandstone and granite. Until then a blow at the rim of such a stone answers "not known".
- OPEN: every number of `grass` and `hide` (`rho_solid`, `e_pa`, `tens_split`, `hard_pa`, `cut_j_m2`, `comp_perp`, `mor`, `grain_m`,
  `flake_force`).
- OPEN: `mor` of sandstone and granite; `comp_perp` and `cut_j_m2` of flint, limestone, sandstone and granite.
- OPEN: `G`, `hardwood`, `moe` and `mor` of `wood_pine_scots`, without which its `cut_j_m2` is of no use, and of `wood_hemlock_w`,
  `wood_pine_ww`, `wood_pine_south`, `wood_spruce_red`, `wood_oak_red_n`, `wood_maple_sugar` and `wood_tulip`; `hardwood` of `wood` and `log`.
- OPEN: `cut_j_m2` of every wood but `wood_pine_red` and `wood_pine_scots`; both hold values measured on Scots pine,
  a stand-in for red pine that its cell marks [unverified].
- OPEN: wear of an edge per metre of cut (`edge.wear`), and the angle of the rim after a flake or a split (`<limit>.rim_deg`).
- OPEN: wet strengths: `mor_wet`, `hard_pa_wet`, `e_pa_wet`, `tens_split_wet`, `flake_force_wet` of the stones (`mor_wet` also of brick
  and adobe), of which only limestone has `e_pa_wet`; every `_wet` key of `grass` and `hide`; and `cut_j_m2_wet` of every
  wood (the shipped values were measured at about 12 % moisture or air-dry). Until then a wet stone, and a cut into wood from fibre saturation on, answer `<material>.<property>_wet`. The cell `wet_share` 0.9 of limestone
  does not say which strength it was measured on; check NBS T349 before it is used.
- OPEN: the length of the slit that an edge shorter than the target leaves (`cut.shorter_than_target`): the answer has only the depth.
- OPEN: what becomes of an edge that does not go in, because the force is too small or the blade no harder than the target
  (named as `edge.wear`).
- OPEN, not named in an answer: a measured edge radius of a fresh flint flake. The tip is taken as half a grain [unverified].
- OPEN, not named in an answer: the wedging of a blade across the grain. The compression strength across the grain stands in
  for the pressure on the faces [unverified], so depths of a cut are upper bounds.
- OPEN, not named in an answer: the splitting (Brazilian) strength of flint. `tens_split` of flint holds bending values.
- OPEN, not named in an answer: which force measurement of flakes is right. The two in the literature differ by 1.5 to 3 times; the
  law uses the load cell of Dibble and Rezek (points of Li et al. 2022, Fig. 5).
