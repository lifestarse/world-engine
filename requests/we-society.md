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
    `SocietyEngine::with_targets(Arc<dyn TargetProvider>)`. Targets are used only when `ChronicleConfig.space` is on.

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
  law from `laws.code`, food_months from `food`).
- NEW (for we-sim law): `StateCard.guard` (sum of the state's settlement card guards, s04 B.5) and
  `law::{PunishmentKind, punishment_kind, punishment_of, sentence}`: an explicit table for the D.3 punishment keys
  (fine-type keys are fines; `fine_and_beating` and `blood_feud_or_great_wergild` are no longer long custody; an
  unknown key is a gap `society.law.punish_key`). Request to we-sim: use these instead of `GUARD_SHARE_OF_ARMY`
  and the local `sentence_of_key` (which maps blood feud to death). `PolityWorld::state_card_at(id, year)` is not
  implemented (it needs recorded yearly state snapshots).
- FIXED: genesis uses the configured tech mode in Schedule and Chronicle mode, and checks `tech_tier(species, year) ==
  spec.tech` (fire cap included) in every mode (s04b C.5 rule 6). Fixed mode keeps the [NEW] override "spec.tech
  replaces the fixed tier" (an owner decision for DECISIONS.md is still needed).
- FIXED: muster ranks follow the head count a formation covers (Hundred >= 50, Thousand >= 500, Voivode >= 5000).
- FIXED: the print-only ignored `polity::tests::probe` is now a real test (five centuries at three tiers keep the s04
  polity invariants and see wars).
- Each fix above was checked by mutation: reverting the implementation (old muster loop, old substring court, Fixed
  genesis mode, zero state guard) makes its new test fail.
- OPEN (upstream, not fixable here): item 3 / `Stores::UNKNOWN` (needs PlanetHandle resource columns or
  `attach_planet` from we-world); known people of a genesis home have no occupation (KnownPerson in we-contracts has
  no occupation field; we-world genesis gives only the head one); `PolityWorld::state_card_at` (needs recorded
  yearly state snapshots; we-sim's PolityTimeline records them meanwhile).
- OPEN: items 1-4, 6, 9-12.

## Integration v3 round 1 (chunk r1-society-port-planet, 2026-12-21)

- RESOLVED: item 1 - the `Society` port is fallible (`Result<_, we_contracts::polity::SocietyFault>`); the
  degenerate-home / empty-map / clamped-roll fallbacks of the port impl are gone (`empty_map` deleted).
- RESOLVED: item 2 - port methods take `SocietyWorld { planet, conditions, biosphere, tech }` (tech =
  `WorldConfig.tech`) and return the lore: `MapLore`, `StateLore`, `HistoryOrigin`, `RestartCause` and the site
  reason enum (`SiteReason`, re-exported as `geo::Reason`) moved to `we_contracts::polity` unchanged.
  The `tech` of `SocietyEngine::new(tech, names)` remains the tech of the inherent `try_*` API only.
- RESOLVED: item 3 / spec-society:SOC-6 - `PlanetHandle::columns() -> PlanetColumns` (cell areas, sea, lake, ice,
  river, flow, next, plate boundary, volcano, seven resources; validated by `PlanetColumns::errors`), implemented
  by we-cosmos `SurfaceHandle` over the we-planet columns. `Surface::from_handle` reads them (fallible:
  `SocietyError::Planet`); the estimates, `Surface.rich`, `Stores::UNKNOWN`, `Surface::from_planet` and
  `SocietyEngine::attach_planet` are deleted. we-planet is now a dev-dependency of we-society.
- RESOLVED: items 9 and 12 - port methods `polity`, `genesis_polity` (-> `Box<dyn PolityQuery>`: now, year,
  advance, state_of, states, state_card -> `PolityCard`, events_for, ledger) and `coexistence`. `PEvent`,
  `PKind`, `Scope`, `PCause`, `LedgerRow`, `LawCode`, `PlaceRef` (= `PolityPlace`) and the coexistence records
  moved to `we_contracts::polity` (same serde form). Not on the port: monthly/daily rows, figures, LOD views
  (still `PolityWorld` inherent).
- RESOLVED: truth:T3 - `KnownPerson.occupation: Option<PropKey>`; genesis_home draws it for parents, siblings,
  partner and cousin from the F.5 job rows open where they live (`household::person_job`, keyed
  `("job", pid)`), none for children and grandparents ([NEW] [unverified], DECISIONS.md 26).
- RESOLVED (2026-12-25): the tech timeline is the port method `genesis_tech`; the inherent `try_genesis_tech` and
  `try_genesis_home_where` are gone (the port's `genesis_home` takes the test of the home's coordinates).
- OPEN: the other inherent `try_*` queries and the tech of `SocietyEngine::new` have no caller outside the tests of
  src/engine.rs. Request: move those tests to the port, then delete both.
- OPEN: a colleague and a boss of a genesis home have no occupation, although they surely work. It needs a rule from the
  head's workplace, not an independent draw (DECISIONS.md 26).
- OPEN: items 4, 6, 10, 11 (items 4, 6 and 10 and the provider of 11: chunk r1-species-profile below).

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
- OPEN: items 4, 6, 10, 11 (items 1-3, 9 and 12: chunk r1-society-port-planet above).

## Integration v3 round 1 status (2026-12-24, chunk r1-species-profile)

Checked by reading the code only: at the time of writing nothing of this chunk is compiled or tested, and no golden was
blessed. Decision and deviations: DECISIONS.md 25.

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
- RESOLVED by chunk r1-society-port-planet (DECISIONS.md 26): items 1, 2, 3, 9 and 12. The port also reports the new
  `NoTargetProvider` and `Targets` errors (`SocietyFault`).
- Unchanged by this chunk, but already met: item 10 - `hist::params_hash` uses `we_core::canon::blake2b64`, and a test in
  `hist.rs` expects the Python value `8c7c59cef594cb8e`. The "OPEN: items ... 9-12" lines above are out of date for it.
