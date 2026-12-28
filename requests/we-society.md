# Requests from we-society

Upstream API needs found while implementing we-society. Each has a local workaround in the crate.

1. **we-contracts `Society` port: fallible methods.** `political_map`, `genesis_home`, `genesis_map`,
   `scene_point` and `point_at` return plain values, but s04b F.2-F.4 define error cases (no species, genesis
   biosphere, no settlement sites at the requested tech, unknown settlement, roll outside [0, 1), no home found).
   Workaround: inherent `SocietyEngine::try_*` methods return `Result<_, SocietyError>`; the port methods return an
   empty map / a degenerate home (which fails `home_setup_errors`, visibly). Request: make the port return `Result`.

2. **we-contracts `Society` port: tech config and lore.** The port has no way to pass `WorldConfig.tech`
   (the engine takes it in `SocietyEngine::new(TechConfig, Arc<NameService>)`), and no way to return the map lore (province language,
   faith, kinship kind, state level/law/house, site reasons). Workaround: `try_political_map` returns
   `(PoliticalMap, MapLore)`. Request: either add lore fields to `PoliticalMap` or a `lore()` port method.

3. **we-contracts `PlanetHandle`: no resources, rivers, lakes, plate boundaries or cell areas.** B.2 needs
   res_fertile_soil / fresh_water / iron / copper / tin / salt / coal, flow, river, next, lake, ice, volcano,
   boundary, cell area fraction. Workaround: `SocietyEngine::attach_planet(&Planet)` registers the full planet by
   fingerprint; without it `Surface::from_handle` estimates fertility and fresh water from rain and warmth and
   assumes no ores/rivers (marked unverified). Request: expose these columns in `CellInfo` (or a
   `PlanetHandle::columns()` accessor), or let `PlanetCosmos::planet` hand out `Arc<Planet>`.

4. **we-checks persuasion for `address_group`.** s04b E.4 calls the persuasion check (p6 `persuade`), but
   we-checks is not a dependency of we-society. Workaround: a local `address::Persuader` trait plus a
   self-contained `KeyedPersuader`. Request: we-links (or whoever owns both) implements `Persuader` over
   we-checks.

5. **we-names person names need a sex.** The genesis home asks for `NameKind::Person` names without a sex
   (falls back to an id string when the service refuses). Request: confirm the intended call for known people of
   a home (`NameRequest::person` with the relation's sex) - the names crate has its own `Sex` type, distinct
   from `we_contracts::scales::Sex`; a `From` impl would help.

6. **SpeciesProfile lacks a manipulator grade and a tech ceiling** (s04b C.3.1 step 2). Workaround: keyed draw
   per species (`society.civ.body`), humans fixed at (grip 0.9, cap 16).

7. **Unused workspace dependency (resolved locally).** we-society's own Cargo.toml no longer lists `indexmap`, and
   `we-cosmos` moved to dev-dependencies (tests only). The root Cargo.toml was not touched.

8. **s01 `KnownPerson` has no sex.** s04b F.5 gives each known person of a home a sex (`person_sex`). Workaround:
   `household::person_sex(seed, relation, person_id)` is public, so a consumer can derive it. Request: add
   `sex: Sex` to `KnownPerson`.

9. **The Society port has no polity query.** The s04 B.5 facade (state cards, events by place, ledgers,
   monthly and daily rows, figures, level-of-detail views) is `world::PolityWorld`, built by
   `SocietyEngine::try_polity_world(planet, conditions, biosphere, year, gifts)`. Request: a port method (or a
   separate `Polity` port) so the scene and knowledge crates can read it without depending on we-society.

10. **we-core: blake2b-64 for params_hash parity (s04 A.1).** The spec's params_hash is blake2b-64 over
    VERSION + Python json.dumps(PARAMS, sort_keys=True) = "8c7c59cef594cb8e". we-core has no blake2b, so
    `hist::params_hash()` hashes the canonical JSON with the we-core hash (marked unverified). Request: a
    `canon::blake2b64(bytes)` helper if Python parity of this value matters.

11. **we-cosmos TargetProvider for the space branch (s04b C.3.4).** we-cosmos is only a dev-dependency here, so
    the crate defines `civ::space::TargetProvider` and ships the [NEW] `SyntheticTargets` (seeded neighbourhood
    of 1-3 same-system bodies and 4-15 nearby systems). Request: we-cosmos (or an integration crate) implements
    `TargetProvider` over sibling planets and `address::stars_within`, plugged in with
    `SocietyEngine::with_targets(Arc<dyn TargetProvider>)`. Targets are used only when `ChronicleConfig.space` is on. [28 Dec 2026, fix/r11-links: the targets are shown with the facts of the country, but not yet used by the history.]

12. **Coexistence query on the port (s04 8.9).** `SocietyEngine::try_coexistence` returns the per-species
    polity layers and contact edges. Request: expose it (or fold it into the polity port of request 9).

## Integration round 1 status (2026-12-20)

- PARTLY: item 5 / item 8 - the port still names known people without a sex and `KnownPerson` still has no sex; we-world now gives everybody a sex (from the relation word, else a keyed draw) and renames people whose name was a placeholder with a sexed name of the home province's language (`genesis::name_people`).
- NEW: `SocietyEngine::try_genesis_home_where(.., ok)` lets the caller test the home settlement's coordinates (we-world passes the livability test).
- OPEN: items 1-4, 6, 9-12 - not implemented; workarounds stay. New finding: a land cell is habitable for the society by its annual mean temperature alone (`geo::capacity`), which places cities of hundreds of thousands where the weather engine and the body model together kill people in the first hot season.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 5 - known persons are named with `NameRequest::person(.., sex)`; fallback to the unsexed name only when the generator refuses.
- RESOLVED: item 8 - `KnownPerson.sex: Option<Sex>` (serde default, skipped when None), filled with `household::person_sex`; we-world genesis takes the sex from it.
- RESOLVED: workspace constants - `KIND_AUDIENCES` exported.
- OPEN: items 1-4, 6, 9-12 (fallible port, tech config, PlanetHandle data, persuasion, polity query, coexistence).

## Integration round 3 status (2026-12-20)

- RESOLVED: clippy finding - the test module of `lib.rs` is now the last item (it stood before `names_sex` / `contract_sex`).
- OPEN: items 1-4, 6, 9-12.

## Integration v2 fixer status (2026-12-21)

- NEW (for we-world request 3): `SocietyEngine::try_genesis_polity(planet, conditions, biosphere, spec, home_year) -> PolityWorld`:
  the polity world of a genesis world (same genesis world, history and population anchor as `try_genesis_map`; a genesis
  biosphere is allowed). Map country ids are history labels; a map place's state is `PolityWorld::state_of(cell)`.
  Request to we-world: back `MapPolity::facts` with it (army, wars, allies from `state_card`, guard from `StateCard.guard`,
  law from `laws.code`, food_months from `food`). The guard is now read per settlement, `PolityQuery::settlement_guard` (DECISIONS.md 67).
- NEW (for we-sim law): `StateCard.guard` (sum of the state's settlement card guards, s04 B.5) and
  `law::{PunishmentKind, punishment_kind, punishment_of, sentence}`: an explicit table for the D.3 punishment keys
  (fine-type keys are fines; `fine_and_beating` and `blood_feud_or_great_wergild` are no longer long custody; an
  unknown key is a gap `society.law.punish_key`). Request to we-sim: use these instead of `GUARD_SHARE_OF_ARMY`
  (done, per settlement: DECISIONS.md 67) and the local `sentence_of_key` (which maps blood feud to death). `PolityWorld::state_card_at(id, year)` is not
  implemented (it needs recorded yearly state snapshots).
- FIXED: genesis uses the configured tech mode in Schedule and Chronicle mode, and checks `tech_tier(species, year) ==
  spec.tech` (fire cap included) in every mode (s04b C.5 rule 6). Fixed mode keeps the [NEW] override "spec.tech
  replaces the fixed tier" (an owner decision for DECISIONS.md is still needed).
- FIXED: muster ranks follow the head count a formation covers (Hundred >= 50, Thousand >= 500, Voivode >= 5000).
- FIXED: the print-only ignored `polity::tests::probe` is now a real test (five centuries at three tiers keep the s04
  polity invariants and see wars).
- Each fix above was checked by mutation: reverting the implementation (old muster loop, old substring court, Fixed
  genesis mode, zero state guard) makes its new test fail.
- OPEN (upstream, not fixable here): `PolityWorld::state_card_at` (needs recorded yearly state snapshots; we-sim's
  PolityTimeline records them meanwhile). Item 3 / `Stores::UNKNOWN` and the missing occupation of known people,
  both listed here before, are resolved in chunk r1-society-port-planet below.
- OPEN: items 1-4, 6, 9-12.

## Integration v3 round 1 (chunk r1-society-port-planet, 2026-12-21, updated 2026-12-25)

Merged into main in 9328eef (2026-12-26): items 1, 2, 9 and 12 (REQ-SOC-PORT-1-2-9-12), item 3 (REQ-SOC-3),
spec-society:SOC-6 and truth:T3 are RESOLVED; `wecargo test --workspace --no-fail-fast` on
the merged tree: 3685 passed, 0 failed, 3 ignored, goldens included.
The goldens this chunk moved were re-derived in cc5744e (reasons in BLESS_LOG.md). What is marked OPEN below stays open.
Decision and deviations: DECISIONS.md 52.

- RESOLVED: item 1 - the `Society` port is fallible (`Result<_, we_contracts::polity::SocietyFault>`); the
  degenerate-home / empty-map / clamped-roll fallbacks of the port impl are gone (`empty_map` deleted). The faults of
  the space branch are `SocietyFault::Targets` (the targets cannot be listed) and `SocietyFault::NoTargetProvider`.
  Tests: `engine::tests::{the_port_refuses_a_home_it_cannot_place, a_bad_key_of_the_household_pack_is_refused,
  the_space_branch_needs_a_provider_and_asks_it_once}`, we-contracts `port_stubs::society_contracts`.
- RESOLVED: item 2 - port methods take `SocietyWorld { planet, conditions, biosphere, tech }` (tech =
  `WorldConfig.tech`) and return the lore: `MapLore`, `StateLore`, `HistoryOrigin`, `RestartCause` and the site
  reason enum (`SiteReason`, re-exported as `geo::Reason`) moved to `we_contracts::polity` unchanged.
  `MapLore.species` is the genesis species a home was placed for (None for a map without a home). The tech timeline is
  the port method `genesis_tech`; the inherent `try_genesis_tech` and `try_genesis_home_where` are gone (the port's
  `genesis_home` takes the test of the coordinates, which holds for the home and for the settlements of the relatives who
  live elsewhere: test `engine::tests::relatives_live_only_where_the_caller_lets_people_live`).
  The `tech` of `SocietyEngine::new(tech, names)` remains the tech of the inherent `try_*` API only.
  Tests: `engine::tests::{the_port_reads_the_world_tech, genesis_follows_the_configured_tech_tier}`, we-world
  `genesis::tests::the_cataclysm_tech_epochs_follow_the_tech_of_the_configuration`.
- RESOLVED: item 3 / spec-society:SOC-6 - `PlanetHandle::columns() -> PlanetColumns` (cell areas, sea, lake, ice,
  river, flow, next, plate boundary, volcano, seven resources; validated by `PlanetColumns::errors`), implemented
  by we-cosmos `SurfaceHandle` over the we-planet columns. `Surface::from_handle` reads them (fallible:
  `SocietyError::Planet`); the estimates, `Surface.rich`, `Stores::UNKNOWN`, `Surface::from_planet` and
  `SocietyEngine::attach_planet` are deleted. we-planet is now a dev-dependency of we-society.
  Tests: `surface::tests::port_surface_reads_the_planet_columns`, `civ::tests::stores_come_from_the_planet_columns`,
  `engine::tests::the_port_refuses_a_planet_with_broken_columns`, we-contracts `port_stubs::planet_columns_catch_bad_rows`,
  we-cosmos `service::tests::columns_carry_the_planet_resources_and_rivers`.
- RESOLVED: items 9 and 12 - port methods `polity`, `genesis_polity` (-> `Box<dyn PolityQuery>`: now, year,
  advance, state_of, states, state_card -> `PolityCard`, events_for (an unknown place is an error), ledger) and `coexistence`. `PEvent`,
  `PKind`, `Scope`, `PCause`, `LedgerRow`, `LawCode`, `LandLaw`, `PlaceRef` (= `PolityPlace`) and the coexistence records
  moved to `we_contracts::polity` (same serde form). `PolityCard.land` is the land law of the state. Not on the port
  (still `PolityWorld` inherent, to be added when a consumer needs them): monthly/daily rows, figures, LOD views, roads, the
  summary, `province_of`, the settlement cards (prices, crafts, market, walls, crime, authority), and of the state card its
  government, factions, treaties, cells and area. Settlement and province numbers are those of the genesis map, state numbers
  the simulator's own (test `engine::tests::the_place_numbers_of_the_polity_port_are_those_of_the_genesis_map`).
  Tests: `engine::tests::{the_port_polity_facade_and_coexistence_follow_the_engine,
  the_port_polity_refuses_a_genesis_biosphere_and_a_bad_gift}`,
  `world::tests::{events_of_an_unknown_place_are_an_error, a_state_of_the_running_year_is_known_once_it_is_founded}`, we-contracts
  `polity::tests::{laws_keep_their_snake_case_form, a_polity_card_round_trips_through_json}`, we-world
  `tests/genesis_full.rs` `polity_facts_come_from_the_polity_simulator`.
- OPEN: `political_map`, `scene_point`, `point_at`, `trip`, `polity`, `coexistence`, `PolityQuery::states`, `events_for` and
  `ledger` of the port have no caller outside tests yet; the running world reads only `genesis_polity` and its state cards.
- RESOLVED: truth:T3 - `KnownPerson.occupation: Option<PropKey>`; genesis_home draws it for parents, siblings,
  partner, cousin, friend, neighbour and landlord from the F.5 job rows open where they live (`household::person_job`,
  keyed `("job", pid)`), and for the colleague and boss, who work with the head, from the rows open at the home whose
  workplace is the head's (`household::coworker_job`, same key; never empty, the head's own row is one of them); none for
  children and grandparents ([NEW] [unverified], s04b F.5, DECISIONS.md 52). we-world genesis copies it to the known
  people of the home.
  Tests: `household::tests::{person_job_draws_only_open_rows, person_job_is_deterministic_and_keyed_by_the_person,
  coworker_job_draws_every_row_of_the_workplace_and_no_other, known_person_works_covers_every_drawn_relation}`,
  `engine::tests::known_people_of_a_home_have_occupations`, we-contracts
  `world::tests::known_person_occupation_is_optional_and_round_trips`, we-world
  `genesis::tests::known_people_bring_their_occupation_into_the_world` and `tests/genesis_full.rs`
  `known_people_of_the_home_keep_their_occupations`.
- OPEN: the other inherent `try_*` queries and the tech of `SocietyEngine::new` have no caller outside the tests of
  src/engine.rs. Request: move those tests to the port, then delete both.
- OPEN: item 11, the consumer only. Items 4 and 6 and the provider of item 11 are resolved and item 10 is met (chunk
  r1-species-profile below). The older "OPEN: items ..." lines above are out of date.

## Integration v3, coordinator round 1 status (2026-12-24, chunk r1-names)

- CHANGED: the constructor is `SocietyEngine::new(tech: TechConfig, names: Arc<NameService>)`; the engine no
  longer builds its own names service. The caller passes the one service of the world: `genesis::Derived.names`
  in we-world, also held by `WorldOracles.names`, whose `generator_hash()` the snapshot stores (s05 8.10).
  `SocietyEngine::names()` returns it. Test: `every_name_comes_from_the_given_names_service` (src/engine.rs).
- OPEN (also listed in requests/we-names.md, same chunk): `SocietyEngine::name` / `person_name`
  (src/engine.rs) drop the `NameError` and return a placeholder, with no gap: "S<cell>-<slot>" for a settlement,
  "P<n>" for a province, "C<id>" for a country, "Street <n>" for the home street, "N<id>" for a known person.
  we-world repairs or reports only persons (`genesis::name_people`, gap `sim.names.person`); the other
  placeholders reach the map and the home address as if they were real names.
  - Needed: we-society returns the failures to the caller with the kind, the key and the `NameError` (`MapLore`,
    `PoliticalMap` and `HomeSetup` have no field for them), and we-world turns each into a gap at genesis.
  - Done when: a test with a names service that cannot compose a name (such as the tight `NamesSettings` of
    `an_unnameable_genesis_person_is_a_gap` in we-world genesis.rs) shows one gap for each unnamed settlement,
    province, country and home street, and none with the default service.
  - Owner: we-society with we-world.
- OPEN: second names generator. `PolityWorld` (src/world.rs: `state_name`, `settlement_name`, `province_name`,
  `state_card`, `card_of`) makes names with `polity::make_name`, not with the shared `NameService`, so a country
  or settlement has another name in a `StateCard` / `SettlementView` than on the political map, and
  `NameService::generator_hash` does not cover it. No wrong save today: the only production reader (`MapPolity`
  through `we_sim::society::facts_of`) drops the names.
  - Needed: `SocietyEngine::polity_of` passes its `Arc<NameService>` to `PolityWorld` (`new` and `from_json`),
    names come from it with the map's keys and languages where the place is on the map, and `make_name` is
    deleted. s04 B.1 asks for this ("If the names subsystem provides generated languages, delegate to it and
    drop this"), so it is not a deviation. Polity state ids are not map country ids (map a place with
    `PolityWorld::state_of(cell)`), so the state name needs a stated rule.
  - Done when: a test shows that the capital of a genesis state has the same name in `state_card` and on the
    genesis map, and another names service changes both; then remove the exception from ARCHITECTURE.md 10.2 and
    DECISIONS 24.
  - Owner: we-society.
- OPEN: item 11, the consumer only (items 1-3, 9 and 12: chunk r1-society-port-planet above; items 4, 6, 10 and the
  provider of item 11: chunk r1-species-profile below).

## Integration v3 round 1 status (2026-12-24, chunk r1-species-profile)

Merged into main in ecf94a8 (2026-12-25): items 4, 6 and 11 (REQ-SOC-4-6-11; of item 11 the provider) are RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3439 passed, 0 failed, 3 ignored, goldens included.
The goldens this chunk moved were re-derived in 85b78f1 (reasons in BLESS_LOG.md). What is marked OPEN below stays open.
Decision and deviations: DECISIONS.md 41.

- RESOLVED: item 4 - `we_links::social::ChecksPersuader` implements `address::Persuader` over the we-checks `persuade`.
  `KeyedPersuader` is removed. `Persuader::persuade` returns a `Result`, and a check without an answer fails the whole
  address. Tests: `address::tests::{a_check_without_an_answer_fails_the_address, only_a_real_refusal_is_counted}`,
  we-links `tests::t_people::{the_persuader_is_the_we_checks_persuasion_check,
  heartening_in_a_scene_uses_the_speakers_persuasion_skill}`; the refusal count is described in requests/we-links.md.
- OPEN (we-links; next to item 4): `AddressKind::Incite` still has no target of its own (s04b E-5). The scene addresses the
  whole own side.
- RESOLVED: item 6 - `civ::Body` is read from `SpeciesProfile.manipulator` and `tech_cap` for every species, humans included
  (the template now has grip 1.0, not 0.9; cap 16 as before). The keyed draw is removed, and a species without a body has
  cap 0, like a species id the world does not have (it no longer gets the body of the lead species). Tests:
  `civ::tests::{bodies_come_from_the_species_profile, no_body_means_no_capability,
  a_vent_ceiling_does_not_lift_the_fire_cap}`.
- OPEN: the rest of s04b C-6. `CivWorld::profile` still sets `war: 1.0`, `plague: 1.0` and always `Tag::Cities`. The
  we-cosmos `Species` record has `war` and `plague` (s03 3.30), but `SpeciesProfile` does not carry them. Request: add both
  to `SpeciesProfile`, fill them in we-cosmos, then read them here. Cities needs a rule in s03 first.
- RESOLVED: item 11, the provider only (see the OPEN consumer below) - we-world `targets::CosmosTargets` implements
  `TargetProvider` over the we-cosmos star map, and `genesis::derive` always plugs it in with `with_targets`. The production `SyntheticTargets` is removed; a type of that name
  is left in the test module of `civ::space` only. `ChronicleConfig.space` without a provider is
  `SocietyError::NoTargetProvider`. Tests: `engine::tests::the_space_branch_needs_a_provider_and_asks_it_once`,
  `civ::space::tests::colonies_go_only_to_targets`, `civ::tests::the_chronicle_uses_the_space_branch`,
  `civ::chronicle::tests::{carried_ships_that_cannot_be_built_here_launch_nothing, a_contact_names_the_planet_met}`, we-world
  `targets::tests::{targets_are_living_planets_of_the_real_star_map, a_living_sibling_of_the_home_world_is_a_target,
  the_ocean_flag_is_false_with_too_little_sea_for_any_aquatic_plan, genesis_works_with_the_space_branch_on}` and
  `genesis::tests::{genesis_asks_the_real_star_map_for_the_targets_of_the_home_world,
  a_broken_star_map_ends_genesis_at_the_first_year}`.
- OPEN: item 11, the consumer. Colonies, contacts, secessions and empires stay in the `Chronicle`: `hist_input` reads only
  Climate and MassExtinction events, `Chronicle::overview`, `CivOverview` and `colony_people` have no caller,
  `Heritage.diaspora` is never read, and the `Civ::overview` of s04b 4b does not exist. Request: a query on `SocietyEngine`
  (for example `try_civ_overview(h, c, b, year)` with the live colonies and their target paths) together with its we-world
  reader (god view, inspect or history facts).
- RESOLVED by chunk r1-society-port-planet (DECISIONS.md 52): items 1, 2, 3, 9 and 12. The port also reports the new
  `NoTargetProvider` and `Targets` errors (`SocietyFault`).
- Unchanged by this chunk, but already met: item 10 - `hist::params_hash` uses `we_core::canon::blake2b64`, and a test in
  `hist.rs` expects the Python value `8c7c59cef594cb8e`. The "OPEN: items ... 9-12" lines above are out of date for it.
