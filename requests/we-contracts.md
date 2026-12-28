# Requests from we-contracts

## 1. we-core: let ActorId be a canonical map key (KEY_MARKER)

`we_core::id::ActorId` is an enum with data (`{"person":N}`) and does not opt in to
`canon::KEY_MARKER`, so `canon::to_canon_string` rejects any `BTreeMap<ActorId, _>`
("map key must be a string, integer, bool, unit variant, id or a KEY_MARKER type").
SiteId already opts in (id.rs ~224). Please do the same for ActorId (text form = canonical JSON of the
value; Deserialize reads both forms).

Workaround in we-contracts: `we_contracts::validate::pairs` / `opt_pairs` serde adapters write such maps
as sorted `[[key, value], ...]` lists (used by FightState, FightArena, RearInfo, ActFacts.entities,
Moment.seen_outcomes). If ActorId opts in, the adapters can be dropped (wire format change).

## 2. Workspace: unused dependency warning

Root Cargo.toml declares `libm` as a workspace dependency that no crate uses yet (cargo warns on every
build). Not a we-contracts problem; noted for the owner of the root manifest.

## 3. we-contracts dropped smallvec and indexmap

The crate's Cargo.toml no longer lists `smallvec` and `indexmap` (unused; cargo warned). No workspace
change needed.

## 4. Info for downstream crates (pass 3, no action needed upstream)

- `BodyConfig.substances` is now `Option<we_contracts::substances::SubstanceTable>` (typed drink/drug/antidote
  rows with an optional PK `SubstanceSpec`), not a free `SimpleMap`. The JSON shape is
  `{"<thing>": {"drink": {"ethanol_g": .., "fed": ..}} | {"drug": {"substance": .., "dose_mg": .., "spec": {..}}} | {"antidote": {"substance": ..}}}`.
- New `we_contracts::social::LegalCode` (s01 8.8): we-society should build `Country.law` with
  `LegalCode::resolve(&cfg.law, polity_death, polity_fine)`; the world law step uses `fine_cut` / `executes`.
- New `IntentIssue::IdText` variant (speech text carrying world-id text; normalize_intent redacts it). Code that
  matches IntentIssue exhaustively must add the arm. The scene/world crate should assert
  `Observation::id_leaks().is_empty()` before it hands an observation to a controller.

## 5. Info for downstream crates (pass 4, no action needed upstream)

- New `we_contracts::perception::SpeechRate { syl_per_s, word_syl }` and `SpeechRates { default, by_lang: BTreeMap<LangId, SpeechRate> }`
  (s01 8.7 per-language speech timing). `BodyConfig.speech_by_lang` (new, default empty) holds per-language entries;
  `BodyConfig::speech_rate()` / `speech_rates()` build them. `SpeechRate::cut(text, max_syllables)` is the world's
  physical truncation of an over-budget line. we-names: please expose a rate per generated language (or leave the
  default); an adapter above layer 1 maps the names crate's numeric language id to `LangId`.
- `Observation` has a new optional field `numeric: Option<NumericDetail>` (s01 4.3 `ObservationDetail::Numeric`
  debug mode). Struct literals of `Observation` must add `numeric: None`. Before handing an observation to a
  controller, the world/scene crate should call `obs.boundary_leaks(ObservationDetail::Coarse)` (world-id text,
  engine numbers, non-finite debug numbers, unheard text) and expect it to be empty, or call `obs.coarse()`.
- The prelude now also re-exports `we_core::gap::{Gap, Known}` and `we_core::canon::Hash128`.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 2 - the unused-dependency warnings are gone (`indexmap` removed from the workspace and from the crates that listed it without using it).
- OPEN: item 1 (ActorId as a canonical map key / KEY_MARKER) - not implemented; the `WhereaboutsRegistry` snapshot workaround in we-world and the string-keyed maps in we-links stay.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `ActorId` is a KEY_MARKER type (`$we_key:ActorId`) with `canon::from_key_or_value`; test `actor_is_a_canonical_map_key`.
- NOTE: new contract fields this round: TieScale Close/Trust, OffenceKind Wounded/Abducted/Robbed/Disobeyed, PerceptFlag Stale, TravelMode Bicycle, FightStatus Fainted/Dead, FactValue Blurred, BodyEnv.water_clean, WaterAt.temp_hours_needed, PerceptionEnv.visibility_m, KnownPerson.sex.

## Integration round 3 status (2026-12-20)

- RESOLVED: requests we-sim 24 (`Effect::ItemHidden`), we-fight 1 (`FightStatus::Grabbed`), we-body 6 / we-sim 22 (`keys::WoundId` re-exports `we_core::id::WoundId`), we-mind 2 (units of `Effect::Need` documented).


## Integration v2 status (fixer lane 0, we-contracts)

Contract-side changes (all additive: new optional fields with serde default + skip when None, new Effect
variants routed by we-sim's existing wildcard arm, appended scale names; HEAD downstream crates compile
unchanged against them):

- we-body 2 (contract part DONE): `BodyEnv.lux`, `BodyEnv.slope_deg` (0..90, as `GroundAt.slope_deg`) and
  `BodyEnv.surface`; `EnvPoint::body_env` fills them from the point's light and ground (tests
  `env_ground_and_light`, `body_env_carries_light_and_ground`). The rest (`MoveEnv::from_body_env`,
  filling the hand-built BodyEnvs) is in requests/we-body.md, r1-body-wiring status.
- we-body 5 (contract part DONE): `scales::BodyEventKind` now names every `we_body::types::BodyEventKind`
  variant (appended after Hangover, so older scale indices are unchanged); `BodyEvent` gained `other`
  (ReleasedHold) and `level` (Shock class, Dehydration pct, Fever/Sepsis add_c_x10) (test
  `body_event_payloads`). The total `impl From<&we_body::types::BodyEvent...>` lives in
  we-body (orphan rule; see requests/we-body.md, r1-body-wiring status). Not carried: the IllnessId of
  FellIll/Recovered (a we-checks DiseaseId; we-contracts does not depend on we-checks).
- we-acts 2 / we-acts-social 3 (PARTLY): new `Effect::EntityState{entity, from, to}` (open state keys of a
  non-place entity; owner Acts) and `Effect::ItemOwner{item, to}` (owner Space); `effect::IdSource` and
  `effect::SeqIds` (same API as we-acts-social/src/contract.rs:196, but SeqIds also round-trips through
  plain serde_json: its tuple-keyed map uses `validate::pairs`). Tests `entity_state_and_item_owner`,
  `seq_ids_are_sequential_and_round_trip`. Requests: we-sim, apply the two new effects (today they reach
  the wildcard arm and are only Routed); we-acts-social, re-export `we_contracts::effect::{IdSource, SeqIds}`
  instead of its own. Still OPEN (each needs a coordinated breaking change, see below): Signature kind
  widening, goods obligations, Need by duration/source, Learn without a FactRef, estimates, stress mood,
  records, fx.
  RESOLVED since (merge 3261b2d, integration v3 round 1, branch fix/r1-effects-contract): we-sim `effects.rs` applies both effects
  (EntityState to `WorldState.entity_states`, except the item keys worn/off, which move the item into and out of
  `PersonSlot::Worn`, and attached/detached, which set and clear `WorldState::attached`; ItemOwner to the item record's `owner`; test
  `entity_state_owner_and_trace_key_are_applied`), we-acts-social re-exports the contract `IdSource` / `SeqIds`,
  and stress mood is `MoodAxis::Stress`. The rest of the OPEN list stands.
- s01 3.9 / 3.19 `env.mud_rain_mm`: default is now None (owner decision "no value"), so it is pending and
  rain alone never makes mud until a world sets it. RESOLVED since: `space.layout.*`,
  `space.residents.*`, `space.places.*` keep the s09 [NEW] defaults where s01 3.19 said unset (DECISIONS.md 22).
- item 1 follow-up (pairs adapters): KEPT. Plain serde_json cannot write an ActorId map key (the KEY_MARKER
  text form is understood only by we_core::canon), and parse/from_value and the knowledge dump use plain
  serde_json; TargetRef keys are not KEY_MARKER types. Test `pairs_stay_the_wire_form`. Needs a DECISIONS.md
  entry from the orchestrator (we-contracts may not edit it).

Not done here because they are breaking for downstream crates that build the record with a full struct
literal or match the enum exhaustively (needs a coordinated change with those crates, in one commit):

- RESOLVED (merge 3261b2d, integration v3 round 1, branch fix/r1-effects-contract): Effect::Trace has `key: keys::TraceKey`
  (the exact family key; `TraceKey::from(TraceKind)` for a core trace), carried through `we_acts::ActEffect::Trace`,
  the acts `TraceRec` / `TraceSeen` / `ActEvent::TraceLeft`, we-acts-social and we-acts-material lowering, we-links
  water earthworks and we-sim. The observation renders it: `WhereView.traces` (`TraceView`: exact key, channel,
  freshness band): we-world `observe.rs` reads the acts trace store and calls we-perception
  `senses::perceive_traces` (`senses/traces.rs`), which decides what the person sees, smells and feels (a trace of
  touch, such as the draft of an aired room).
- RESOLVED (same merge): `MoodAxis::Stress` (spec-mind-perc:F1), routed to `mood.stress_add` by we-mind;
  Effect::EntityState and Effect::ItemOwner are applied by we-sim (`WorldState.entity_states`, or the worn slot and
  `WorldState::attached` for the joined item keys worn/off/attached/detached; `Item.owner`);
  we-acts `lower` and we-acts-social `contract::lower_one` / `lower_one_in` produce them.
- Signature `kind`: literals in we-acts outcome.rs:523, we-sim ports.rs:87, tests_pass4.rs:62.
- ObligationOp goods form: exhaustive match in we-mind person/obligations.rs:215-229.
- RESOLVED (merge fb45ab9, integration v3 round 1, branch fix/r1-act-facts-fields): BodyCaps / ActFacts / EntityFacts / ActFrame
  fields (we-acts 1). `BodyCaps` has `manual`, `mouth_free`, `slots` and `speed_m_s`, `ActFacts`
  has `consent`, `EntityFacts` has `item_kind`, and `ActFrame.unbound` is `Vec<Unbound>` (a name with its role).
  we-world `act_facts_without` (through `own_facts`) fills them, except `consent`, for which the world has no record. See the chunk section of
  requests/we-acts.md.
- PARTLY RESOLVED (same round and branch): we-acts-material 5. The contract needs no new field: `EntityFacts` gets no
  food, craft or tool attachments, we-world stages those as typed facts, with the mark `sharp` for a thing in the open
  state `sharpened`. The mark `mark:sharp` of craft.sharpen sets that state too. Still OPEN in we-world: a store for
  the other craft marks and any record of a blunt or worn edge. See the chunk section of requests/we-acts-material.md.
- ActorSheet.body_state (we-fight 5/12/13/15): literals in we-links scene.rs:161, we-fight stub.rs:122.
  (DONE since: see the r1-fight-ports status at the end.)
- CombatantInfo hungry/eats (we-fight 2): we-links we-links/src/fight/ports_and_opening.rs:242, we-fight tests.
- WeaponRecord range/contact/skill (we-fight 8): we-fight kernel.rs:347, stub.rs:61/65, tests.
  (Both DONE since, with `CombatantInfo.species_card`: see the r1-fight-records status at the end.)
- SpeciesProfile mass/sexes (we-cosmos 3), PlanetConditions.hydrothermal_vents (we-cosmos 4): literals in
  we-cosmos species.rs:270/326/536, service.rs:411, we-society we-society/src/engine/tests.rs:16/1033.
- Place.key / Address, Percept.dist_m / place (we-space 2-5, 7, 8): many literals in we-links, we-space,
  we-perception, we-world, we-environ.
- Port signatures (we-fight 4/6, we-body 10, we-cosmos 1/2/6, we-society 1/2/9/12): FightPorts, PlanetCosmos,
  Life and Society are implemented in we-fight, we-links, we-cosmos and we-society; changing a method is breaking.
  (we-fight 4/6 and we-body 10 DONE since: see the status of r1-fight-ports and r1-fight-records at the end. The others
  stay open.)

## Integration v3 round 1 (chunk r1-society-port-planet)

- DONE: we-society 1/2/9/12 port change (new module `polity`, `Society` methods take `SocietyWorld` and
  return `Result<_, SocietyFault>`), we-society 3 (`PlanetHandle::columns`, `PlanetColumns`, `PlateBoundary`).
  Implemented in we-society, we-cosmos and the port stubs; used by we-world genesis. Decision and deviations:
  DECISIONS.md 52. `PolityQuery::events_for` is fallible: an unknown place is an error.
- RESOLVED: truth:T3 - `KnownPerson.occupation` (serde default, skipped when None), filled by we-society for everybody
  of a genesis home except children and grandparents: requests/we-society.md, same chunk.
- DONE, also on the port: `genesis_tech` (the tech timeline), `MapLore.species` (the genesis species of a home),
  `SocietyFault::{Targets, NoTargetProvider}` (the space branch) and `PolityCard.land` (`LandLaw`).
  Tests: `port_stubs::{society_contracts, planet_columns_catch_bad_rows}`,
  `polity::tests::{laws_keep_their_snake_case_form, a_polity_card_round_trips_through_json}` and
  `world::tests::known_person_occupation_is_optional_and_round_trips`; the tests of the implementations are listed in
  requests/we-society.md, same chunk.
- With this the `Society` part of "Port signatures" in the v2 list above is done; `FightPorts` and we-body 10 stay.
- Merged into main in 9328eef (2026-12-26): REQ-SOC-PORT-1-2-9-12, REQ-SOC-3 and truth:T3 are RESOLVED. The test result
  and the goldens are in requests/we-society.md, same chunk.

## Integration v3 coordinator round 1 status (chunk r1-docs-decisions)

- RESOLVED: item 1 follow-up (pairs adapters) - DECISIONS.md 23 records that `pairs` / `opt_pairs` stay the
  wire form of ActorId-, TargetRef- and tuple-keyed maps (test `pairs_stay_the_wire_form`).
- RESOLVED: s01 3.19 vs s09 2.10 (`space.layout.*`, `space.residents.*`, `space.places.*`) - DECISIONS.md 22:
  the s09 [NEW] defaults stay (no code change: the defaults already matched s09); unsetting a key makes it pending.
  The s01 3.19 sketch is corrected. Test `config::tests::space_defaults_follow_s09` pins every s09 value, the
  transport table included, and the pending/round-trip behaviour of an unset key. What a mechanic does with an unset key: DECISIONS.md 22.

## Integration v3 round 1 status (2026-12-21, chunk r1-fight-ports)

The FightPorts change of the "Not done here" list above, contract part (crates/we-contracts/src/fight.rs, scales.rs).
Decisions: DECISIONS.md 37-38. The we-fight and we-links side, with its own open points, is in requests/we-fight.md and
requests/we-links.md.

- RESOLVED: we-fight 4 - `FightPorts::passive_attention(observer, &FightSignal, env)` with
  `FightSignal{distance_m, size_m, occluded, source_db, ambient_db}`; new `FightEnv.blow_db` and `FightEnv.ambient_db`
  (checked finite in test `state_queries`).
- RESOLVED: we-fight 5 - `FightPorts::env_advance(sheet, &PlaceEnv, ..)` with `PlaceEnv{body_env, statuses, posture, airway}`,
  and `BodyEnvEventKind::{Under, Surfaced}`.
- RESOLVED: we-fight 6 - `FightPorts::morale(state, actor, events, rng)`: the port now gets a stream.
- RESOLVED: we-fight 12, 13 - `ActorSheet.body: BodyState` (the `ActorSheet.body_state` of the list above) carries the core
  temperature, shivering reserve, immersion, breath, numb-hands and choke clocks. Serde default, not written when at rest
  (test `body_state_rides_on_the_sheet`).
- RESOLVED: we-fight 15, contract part - `scales::Airway{Open, Water, Compressed}` in `PlaceEnv.airway`. `FightStatus::Dead`
  exists since round 2. The heat model of item 15 is a we-checks request and stays open in requests/we-fight.md.
- DECIDED: we-fight 7 - no op list on `FightEvent` (DECISIONS.md 37), so no contract change.
- OPEN, not touched by this chunk: the rest of the "Not done here" list, including the port signatures of we-cosmos 1/2/6
  and we-society 1/2/9/12. (we-fight 2, we-fight 8 and we-body 10: see the next status.)

## Integration v3 round 1 status (2026-12-24, chunk r1-species-profile)

Merged into main in ecf94a8 (2026-12-25): the contract parts of REQ-COSMOS-3, REQ-COSMOS-4, REQ-COSMOS-PORTS and REQ-SOC-4-6-11 are RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3439 passed, 0 failed, 3 ignored, goldens included.
The goldens this chunk moved were re-derived in 85b78f1 (reasons in BLESS_LOG.md). What is marked OPEN below stays open.
Decision and deviations: DECISIONS.md 41.

Of the "Not done here" list in the v2 section:

- DONE: SpeciesProfile mass/sexes (we-cosmos 3) - new required fields `mass_kg` (> 0), `sex_system`, `manipulator` (0..1) and
  `tech_cap` (0..=`TECH_CAP_MAX` = 16; the last two are we-society 6). Tests:
  `world::tests::{species_profile_body_ranges, species_profile_new_fields_required, species_profile_round_trip}`.
- DONE: PlanetConditions (we-cosmos 4) - new required field `hydrothermal_vents`. Test:
  `world::tests::planet_conditions_vents_required_and_round_trip`.
- DONE: the `PlanetCosmos` and `Life` part of "Port signatures" (we-cosmos 1/2/6) - every method except `cache_info` returns
  `PortResult` (`error::PortError`), and `Life::genesis_body` takes `&SpeciesProfile`. we-cosmos 6 is settled by the call order
  documented on `PlanetCosmos::genesis_world`, not by a signature. Test: `port_stubs::planet_and_cosmos_contracts`.
- Not part of this chunk: the `Society` port (we-society 1/2/9/12; done by chunk r1-society-port-planet, DECISIONS.md 52);
  `FightPorts` (we-fight 4/6); we-body 10; and the other entries of that list.
- Remaining limit: `BodyDraft.sex` is still the two-valued `Sex`, although the profile names the species' own sex system.

## Integration v3 round 1 status (2026-12-25, chunk r1-fight-records)

Merged into main in 2220bec (2026-12-25): the contract parts of REQ-FIGHT-2, REQ-FIGHT-8 and REQ-BODY-10 are RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3493 passed, 0 failed, 3 ignored, goldens included.
What is marked OPEN below stays open.

Decision: DECISIONS.md 42. The we-fight and we-links side is in requests/we-fight.md and requests/we-body.md.

- RESOLVED: we-fight 2 - `CombatantInfo.{hungry, eats, species_card}`, `DietItem`, `SpeciesCard{run, swim}` (test
  `combatant_info_carries_hunger_diet_and_species_card`). The contract part is done; the running world admits no beast to a
  scene yet, so the three fields hold a value only in tests (OPEN in requests/we-world.md, chunk r1-fight-records, w3 3.4).
- RESOLVED: we-fight 8 - `WeaponRecord.{skill, contact_cm2, range_m}` and `is_ranged()` (test `weapon_record_range_makes_it_ranged`).
- RESOLVED: we-body 10, contract part - `AidResult.degree` and `Effect::Aid{degree}` instead of `ok` (tests
  `aid_result_carries_the_degree_of_the_check`, `aid_carries_the_degree_of_the_check`). The signature of `FightPorts::aid` is unchanged. `WoundSpec.id: Option<WoundId>` keeps the id a wound
  has at its source, so an `Effect::Aid` of the same batch finds it (test `a_wound_carries_the_id_its_source_gave`).
