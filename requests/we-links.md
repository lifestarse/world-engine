# Requests from we-links

Each one has a local workaround in we-links; none of them blocks the build.

1. **we-space formation: `Formation.slots: BTreeMap<ActorId, Slot>` cannot be written as JSON** ("key must be a string": `ActorId` is an enum key). Please serialise it with `we_contracts::validate::pairs`. Workaround: we-links `formations::forms_serde` writes the formations through a mirror struct.
2. **we-hazards local: a scene harm entry that needs only the event, the people, a dice source and the params.** `scene_resolve` wants a whole `SettlementCtx` and a weather source; we-links `hazards::harm_step` builds a placeholder settlement context and a no-weather source to call it.
3. **we-fight kernel: a morale hook.** `KernelPorts::morale` has no way to take a fear shift (society intimidation/heartening), group cohesion or extra morale events (formation threats, fleeing neighbours, back exposed). we-links `fight::ScenePorts::morale` therefore reimplements the w2 3.11 morale rule for persons and falls back to the kernel only for creatures.
4. **we-fight / we-contracts: weapon reach of an unknown weapon key.** A scene item of kind weapon whose spec is not in `we_checks::combat::Catalog` fights as a plain thing (gap `fight.unknown_weapon`). A catalogue lookup by item spec, or a weapon record on the item contract, would remove the guess. (Natural weapons of beasts are now sized locally: `creatures::natural_weapon_of` registers `<part>.<actor>` rows in the scene's kernel catalogue.)
5. **we-perception sound tables: a "run" row** (sound of a running person, dB at 1 m). we-links uses `space::RUN_DB_1M = 60.0` marked `[unverified]` for the chase "still heard" test.
6. **we-perception / we-body: a hearing-loss figure of a person.** The scene carries `SceneActor.hearing_loss_db` (0 = normal, infinite = deaf) and uses it for speech and the chase. `population::apply_profile` now fills it from `BodyProfile.hearing_db` when the host builds the actor from a profile; a deafness condition (infinite loss) still has no upstream source.
7. **we-environ / we-space: wall and door sound losses by building type.** w2 3.8 takes the wall loss from the building of the place and the closed-door loss from the door's building. we-links reads `LinkConfig.wall_loss_db` (None -> `perception::WALL_LOSS_DB = 45` [unverified] with gap `perception.no_wall_loss`) and `LinkConfig.door_loss_db` (20 dB [unverified]).
8. **we-sim: a person's species card.** `world_hooks::WorldActionContext::species_hands` gives every person two hands; a species table with hand counts would make `needs_check` exact for non-human sapients.
9. **Workspace manifest: `libm` is an unused workspace dependency** (cargo warns on every build of any crate).
10. **we-sim polity facts: the food stock of a country.** w2 3.11 sizes bodies by `food_months` of the country (else the settlement). `PolityFacts` has no food field, so the link keeps `LinkWorldData.food_months` / `site_food_months`, filled by the host (`knowledge::record_food` from a we-society `StateCard`). A `food_months: Option<f64>` on `PolityFacts` (from `StateCard.food` in `we_sim::society::facts_of`) would let the link read it from the oracle.
11. **we-sim person creation: population and parents.** `WorldState::add_person` builds every body with `PopulationParams::default()` and no parents. w2 3.11 wants the country population (heredity, nutrition, climate) and the [mother, father] heredity. we-links offers `population::{population_of, parent_ids, profile_args, profile_of}`; we-sim (or we-world) could call the same rule when it materialises a person.
12. **we-cosmos / we-body: a SpeciesId for a fauna species.** The we-body fauna names species by ecology row; there is no mapping to a life-model `SpeciesId`. we-links derives a stable id per name (`creatures::fauna_species_id`, domain `links.fauna.species_id`, never 0 or 1 = human).

Resolved since pass 1 (no longer requested): the w2 10 world hooks are implemented in we-links (`world_hooks::WorldActionContext` over `we_sim::WorldState`); daily work attendance and the law step stay in we-sim's daily pipeline (`Attendance`, `Law`), and the link hands scene cases to `we_sim::law::record_offence` / `take_new` directly; kin terms come from the we-sim households (`society::kin_term`). Since pass 3: `LinkWorld` carries `oracles: Option<&WorldOracles>` (`LinkWorld::new(st, data).with_oracles(&or)`), so install runs the polity refresh and scene end runs the law step of the scene's settlement; the arena now has exits (the scene door plus `SpaceState.exits`).

Notes from pass 5 (no action needed upstream, for the architecture text):

13. **Perceive point now opens with a sensing pass.** `pipeline::SENSE = [Hazards, Perception]` (new `Link::sense` hook) fills the raw percepts (hazard cues, base sight and hearing with the sleepers' wake rolls, gestures) before the w2 3.1 chain `[Acts witness, Body wake, Perception attention, Society guess]` runs. Without it, wake and witness ran on an empty map. If ARCHITECTURE.md lists the Perceive systems, it could mention the pre-pass.
14. **we-environ / we-contracts: air pressure at a point.** The quench uses the boiling point of water at `Scene.air_bar` (default 1.01325 bar, host-set; None = 100 C with the gap `fire.no_air_pressure`). An air pressure on `EnvPoint` would let the scene read it from the environment.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 9 - the unused workspace `libm` warning is gone.
- PARTLY: item 11 - `PersonCore` now records `mother`/`father` for people born in the world (`we_sim::vital`), and everybody has a sex; bodies are still built with `PopulationParams::default()` and take nothing from the parents.
- OPEN: items 1-8, 10, 12-14 - not implemented; workarounds stay.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `Formation.slots` and the links `forms` map use `we_contracts::validate::pairs`; the local `forms_serde` module was removed (wire format unchanged).
- RESOLVED: the pass-5 scene clock - `advance_clock` sets `seconds = moment * step_s` (no drift; test `scene_clock_is_moment_times_step_without_drift`).
- OPEN: items 2-8, 10-14.

## Integration round 3 status (2026-12-20)

- RESOLVED (finding): `fire::acts::hazard_fires` no longer lights a place whose hazard fire has burnt out (`BurningPlace::burning_at`).
- OPEN: items 2-8, 10-14.
