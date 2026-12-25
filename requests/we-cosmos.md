# Requests from we-cosmos

Nothing here blocks the crate; each item is worked around locally as noted.

## we-contracts
1. `PlanetCosmos` and `Life` port methods are infallible. A forged `PlanetRef`, an out-of-tree path or a
   planet-model error has no channel. Workaround: fallible `try_*` inherent methods on
   `PlanetCosmosService`; the port folds bad paths into the tree (component modulo fan-out) and panics with
   the cause on forged refs or generation failures. Request: return `Result`.
2. `Life::genesis_body(spec, stream)` gets no species profile. Workaround: `LifeService` remembers the lead
   species of the last `genesis_biosphere` call. Request: pass `&SpeciesProfile` (or the biosphere).
3. `SpeciesProfile` has no body mass and no sex list. Port `brain_power` uses mass factor 1; `BodyDraft.sex`
   maps species with other sex systems onto Female/Male. Request: add `mass_kg` and the sex system, or carry
   the full species record id so consumers can ask `LifeService::species`.
   Pass-3 workaround: port `brain_power` now estimates the mass from the lifespan by inverting the species
   generator's allometry (`life::service::profile_mass_factor`, mass = (life/30)^5 kg, factor clamped 0.25..4,
   exactly 1 for the template; [NEW], unverified).
   Pass-4 workaround: an opt-in species registry. `LifeService::remember_species(&[Arc<Species>])` /
   `remember_biosphere(&PlanetConditions, year)` register full records, and then `brain_power`,
   `young_body` and `genesis_body` (port and inherent) use the real mass and the species' own sexes for a
   profile that exactly matches a registered record. Sexes are still folded onto Female/Male by index parity
   in `BodyDraft.sex`. Nothing is registered automatically, so port results never depend on unrelated
   earlier queries. The engine should register the biospheres it simulates, including after a load.
4. `PlanetConditions` has no tectonics/volcanism/vents field, so aquatic species caps need a side channel
   (`LifeService::set_env(planet_id, LifeEnv { vents })`, set by `PlanetModel::with_life`). Request: add
   `hydrothermal_vents: bool`.
5. `LifeConfig` has no `Default`.
6. The genesis preset is only seen by `genesis_world(seed, spec)`; every other port call takes a bare
   `PlanetRef`. The service therefore keeps a per-seed preset registry, and the engine must call
   `genesis_world` again after loading a save before querying the first world. Request: either put the preset
   into `PlanetRef`/world header handling, or document the call order in the port.

## we-astro
7. `orbits::secular_inputs`, `default_belts` and `key_to_hex` are `pub(crate)`; the single-planet system
   mirrored for ordinary planets (`assembly::mirror_system`) hand-builds belts and leaves `seed: None`.
   Request: a public constructor for a `StarSystem` from explicit bodies.

## we-planet
8. Plate boundaries carry a kind but no relative plate velocity, and volcanoes are a per-cell column without
   a type. The cataclysm planet input (`PlanetModel::cataclysm_planet`) uses fixed typical rates per boundary
   kind and thresholds on the volcano column (marked unverified). Request: expose plate velocities and a
   volcano list.
   Pass-2 workaround: `we_cosmos::assembly::plate_euler` draws a keyed Euler pole per plate index
   (0.2..1.2 deg/Myr, [NEW], unverified) and boundary rates are |(w_a - w_b) x r| R between the cell's
   plate and a neighbouring plate. When we-planet exposes its own plate motion, swap it in.
10. (we-society / we-world) The cataclysm input's `regions` are now produced from landmasses with
   population 0 (`assembly::landmass_regions`). The society-aware layer must fill them with
   `CataclysmPlanet::set_population(&BTreeMap<id, persons>)` or replace them with `with_regions`
   (we-society depends on we-cosmos, so we-cosmos cannot call it). `CataclysmPlanet::validate()` implements p5 2.2.
9. `may_have_life`/`describe` are called twice per planet (before and after the sky judge). A single entry
   point taking a moon/spin verdict callback would halve the work.


## Pass-5 notes
11. (we-contracts, item 2 again) `Life::genesis_body` is still stateful when `spec.species` is None: it uses the
    lead species of the last `genesis_biosphere` call of that service. A requested species (the template or a
    registered record) is now history-free, and `LifeService::genesis_body_for(&Biosphere, spec, rng)` is the
    pure form. Until the port takes the biosphere, the engine should use one `LifeService` per world.
12. (we-contracts, item 6 again) The preset registry now covers the whole genesis star system: under an Earth or
    Random preset the other planets of the first world's system share the preset star and take the bodies of
    the genesis orbit system slot by slot (`chain::preset_slots`); `planets_of` lists only the slots that hold a
    body. The address-tree fan-out is preset-blind, so a catalogue with more bodies than slots (Earth: 8 vs the
    seed's fan-out) leaves its outer bodies unaddressable.
13. (docs, not code) ARCHITECTURE.md (row 8, decision 18) still says the Wanderer, WorldLaws, trajectory and tube
    are an optional `wanderer` feature of we-cosmos; DECISIONS.md 2 drops them with no feature flag. This crate
    follows DECISIONS.md. Someone with edit rights on ARCHITECTURE.md should bring the two into line. The s02 6
    tube invariants (split invariance, radius nesting, rate 0.3141592) have no counterpart for the same reason.
14. `PlanetCosmosService::new` now returns `CosmosResult` and rejects subdiv outside 2..=7 and zero cache sizes.
    `CosmosConfig` gained `habitat: HabitatOptions { exact_until, clamp_life_delay }` (s02 7.5 and 7.6 flags, both
    off by default; serde default).

## Integration round 1 status (2026-12-20)

- OPEN: nothing in this file was implemented upstream in this round; every local workaround named above is still in place and still needed.

## Integration round 2 status (2026-12-20)

- OPEN: items 1-14. Not taken up this round (fallible ports, species profile, preset registry are larger contract changes).

## Integration round 3 status (2026-12-20)

- RESOLVED: item 7 - `we_astro::orbits::{key_to_hex, default_belts, secular_inputs}` are public; `assembly::mirror_system` uses `secular_inputs` and `default_belts` instead of hand-built rows.
- RESOLVED (we-world 8): the cataclysm record has a typed `From` into the hazards input (in we-hazards).
- NOTE: item 5 - `LifeConfig` is documented in we-contracts as "REQUIRED, no default"; no Default was added.
- OPEN: items 1-4, 6, 8-14.

## Integration v2 status (2026-12-20, we-cosmos fixer)

- CLOSED (NOTE): item 14 records an API change already made (`PlanetCosmosService::new` returns `CosmosResult`;
  `CosmosConfig.habitat`). Nothing is requested.
- OPEN (docs, outside this crate): item 13. ARCHITECTURE.md lines 79, 138 (row 8), 1888 (decision 18), 1935 and
  1984 (porting table) still describe a `wanderer` feature of we-cosmos; DECISIONS.md 2 drops it with no feature
  flag. The owner of ARCHITECTURE.md must edit those lines; this crate follows DECISIONS.md.
- OPEN (low priority, performance only): item 9. `chain::judge` calls `we_planet::describe` once with the base
  overrides and once per sky-judge iteration with the moon/spin overrides; the inputs differ, so the calls cannot
  be merged inside this crate. Needs a we-planet entry point taking a moon/spin verdict callback.
- Tests: `tests/chain.rs::default_genesis_models_build_at_subdivision_5` is no longer `#[ignore]`d (about 10 s
  under the test profile). `tests/golden.rs::frozen_weather_output` is a NEW baseline golden of the hourly
  weather output (the model fingerprint only hashes the weather engine's climate input); it is not a re-bless.

## Integration v3 coordinator round 1 status (chunk r1-docs-decisions)

- RESOLVED: item 13 - ARCHITECTURE.md (decisions at a glance, crate row 8, section 12 decision 18, open question 2,
  porting table) now says the Wanderer / WorldLaws / anchoring / trajectory / tube are dropped with no feature
  flag, as DECISIONS.md 2 says. The s02 6 tube invariants have no counterpart, and that is now stated there.
- OPEN (low priority, performance only, deliberately not done): item 9. `we_planet::describe` is grid-free
  (star, body, interior, atmosphere only), so each extra sky-judge call is cheap next to `generate`. Each
  iteration also changes the planet inputs (moons, obliquity, rotation, lock), so the body physics would be
  recomputed inside a callback anyway. A callback entry point would add we-planet API for little gain; revisit
  only if a profile shows `chain::judge` as hot.

## Integration v3 round 1 status (2026-12-24, chunk r1-species-profile)

Merged into main in ecf94a8 (2026-12-25): items 1 and 2 (REQ-COSMOS-PORTS, with item 6 settled by documentation), 3 (REQ-COSMOS-3) and 4 (REQ-COSMOS-4) are RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3439 passed, 0 failed, 3 ignored, goldens included.
The goldens this chunk moved were re-derived in 85b78f1 (reasons in BLESS_LOG.md). What is marked OPEN below stays open.
Decision and deviations: DECISIONS.md 41.

- RESOLVED: item 1 - every `PlanetCosmos` and `Life` method except `cache_info` returns `PortResult` (`PortError`:
  `BadAddress`, `ForgedRef`, `BadArg`, `Unavailable`). A bad path is refused instead of folded, a forged ref is an error
  instead of a panic (`address::check_ref` checks the fan-out and the id). we-world genesis reports a path outside the tree
  and a requested species the planet does not have as `GenesisError::Spec` (we-cli exit 1, code `genesis_spec`), and the
  other cosmos failures as `GenesisError::Cosmos`.
  Tests: we-cosmos `service::tests::refs_and_refusals`, we-contracts `port_stubs::planet_and_cosmos_contracts`. For the
  `Spec` / `Cosmos` split only, since genesis already took the fallible `try_genesis_world`: we-world
  `genesis::tests::a_planet_path_outside_the_tree_is_a_spec_error`, we-cli `tests/e2e.rs`
  `a_planet_path_outside_the_tree_is_a_usage_error`.
- RESOLVED: the two new error paths of genesis have tests. A refusal of the life model in `PlanetModel::with_life`: we-world
  `genesis::tests::conditions_the_life_model_refuses_end_genesis_with_its_error`, we-cosmos
  `assembly::tests::{with_life_hands_on_a_refusal_and_sets_no_biosphere, a_model_says_what_its_failed_search_met}`. A broken
  star map: we-world `genesis::tests::a_broken_star_map_ends_genesis_at_the_first_year`.
- RESOLVED: items 2 and 11 - `Life::genesis_body(&SpeciesProfile, &GenesisSpec, Stream)` depends on its arguments alone.
  The remembered lead species and `genesis_body_for` are gone. Test
  `life::service::tests::genesis_bodies_are_pure_in_their_arguments`.
- RESOLVED: item 3 - `SpeciesProfile` carries `mass_kg`, `sex_system`, `manipulator` and `tech_cap`, all required on read.
  The estimate `profile_mass_factor` and the registry (`remember_species`, `remember_biosphere`) are gone. Tests:
  `life::service::tests::{profiles_carry_mass_sexes_grip_and_cap, brain_power_follows_the_profile_mass}`, we-contracts
  `world::tests::{species_profile_body_ranges, species_profile_new_fields_required, species_profile_round_trip}`.
  Remaining limit: `BodyDraft.sex` is two-valued. An even index in the species' sex list is Female, an odd one Male, and
  a requested sex that the species has no body for is an error.
- OPEN (we-sim item 41, we-body, we-world; follows from item 3): `mass_kg` does not shape the people of a running world yet,
  and `sex_system` decides only the sex of the genesis head of a native species (we-world `genesis::genesis_sex`, through
  `LifeService::genesis_body_of`; a sex the species has no body for is `GenesisError::Spec`). No engine code calls
  `brain_power` or `young_body`. we-sim `WorldState::add_person_at` builds every body with
  `we_body::profile::make_profile`, which takes no species, so a resident of a native species still gets a human mass,
  height, age and span, and everybody but that head gets one of two sexes from an even draw or the relation word. Genesis
  records this as the gap `world.genesis.species_body`. Needed: a species body reference in `make_profile` and
  `BodyProfile::grow`, then the profile passed in from `add_person_at`, then `Roster::draw` and `vital::births` by sex
  system. (`manipulator` and `tech_cap` do reach the world, through the we-society tech tree; `manipulator` also
  through the species gate of the act pipeline, we-world
  `dispatch::tests::the_grip_of_the_species_gates_the_acts_of_its_people`. `hydrothermal_vents` reaches
  the species profiles, but its cap of 2 changes nothing in society, because a species without fire stays Neolithic: s04b
  C.5 rule 1.)
- RESOLVED: item 4 - `PlanetConditions.hydrothermal_vents` is filled by `service::hydrothermal_vents` (plate tectonics or
  volcanism >= High, and a sea); `LifeService::set_env` and `LifeEnv` are gone. Tests:
  `life::service::tests::vents_change_aquatic_caps`,
  `service::tests::{vents_need_a_driven_interior_and_a_sea, far_card_equals_the_planet_card}`, we-contracts
  `world::tests::planet_conditions_vents_required_and_round_trip`.
- RESOLVED by documentation (the second option of the request): item 6 - the preset is still a per-seed registry in
  `PlanetCosmosService` and not part of a `PlanetRef`. The trait doc of `PlanetCosmos` and of `genesis_world` in we-contracts
  `ports.rs` now says that `genesis_world` comes before any query of the genesis system, also after a load, and what a
  missing call gives (the ordinary planet at that address, with no error). we-world makes the call in `genesis::derive`,
  on creation and on load. Tests: `service::tests::{the_preset_changes_only_the_first_world,
  a_refused_path_registers_nothing}`; no test covers a missing call.
- RESOLVED by documentation: the call-order part of item 12, by the same port contract as item 6.
- OPEN: the rest of item 12 - the address-tree fan-out ignores the preset, so the outer bodies of a larger catalogue
  have no address.
- Not part of this chunk: items 5, 7-10, 13 and 14.
