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

Resolved since pass 1 (no longer requested): the w2 10 world hooks are implemented in we-links (`world_hooks::WorldActionContext` over `we_sim::WorldState`), but no production code builds the context yet (tests only); live moves use `WorldOracles::road_minutes`; daily work attendance and the law step stay in we-sim's daily pipeline (`Attendance`, `Law`), and the link hands scene cases to `we_sim::law::record_offence` / `take_new` directly; kin terms come from the we-sim households (`society::kin_term`). Since pass 3: `LinkWorld` carries `oracles: Option<&WorldOracles>` (`LinkWorld::new(st, data).with_oracles(&or)`), so install runs the polity refresh and scene end runs the law step of the scene's settlement; the arena now has exits (the scene door plus `SpaceState.exits`).

Notes from pass 5 (no action needed upstream, for the architecture text):

13. **Perceive point now opens with a sensing pass.** `pipeline::SENSE = [Hazards, Perception]` (new `Link::sense` hook) fills the raw percepts (hazard cues, base sight and hearing with the sleepers' wake rolls, gestures) before the w2 3.1 chain `[Acts witness, Body wake, Perception attention, Society guess]` runs. Without it, wake and witness ran on an empty map. If ARCHITECTURE.md lists the Perceive systems, it could mention the pre-pass.
14. **we-environ / we-contracts: air pressure at a point.** The quench uses the boiling point of water at `Scene.air_bar` (default 1.01325 bar, host-set; None = 100 C with the gap `fire.no_air_pressure`). An air pressure on `EnvPoint` would let the scene read it from the environment.
15. **we-world: the `space` configuration of a world.** OPEN. `WorldActionContext::new` fills in `SpaceConfig::default()`, and the engine configuration has no `space` section, so no running world can set a `space` key (DECISIONS.md 22). Nothing outside tests builds the context yet. Its first production caller should add the section and pass it in, with a test that a changed opening hour changes the answer.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 9 - the unused workspace `libm` warning is gone.
- PARTLY: item 11 - `PersonCore` now records `mother`/`father` for people born in the world (`we_sim::vital`), and everybody has a sex. (The bodies: see the next row.)
- MENDED IN CODE (28 Dec 2026, fix/r11-links; not built yet): item 8 - the card of a person's species comes from its profile and his age (`we_cosmos::life::species_card`, DECISIONS 101). Items 10 and 11 - the food stock of the country and the recorded parents reach the body when the person is made (`sim.population.food`, DECISIONS 84 and 97).
- OPEN: items 1-7, 12-14 - not implemented; workarounds stay.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `Formation.slots` and the links `forms` map use `we_contracts::validate::pairs`; the local `forms_serde` module was removed (wire format unchanged).
- RESOLVED: the pass-5 scene clock - `advance_clock` sets `seconds = moment * step_s` (no drift; test `scene_clock_is_moment_times_step_without_drift`).
- OPEN: items 2-8, 10-14.

## Integration round 3 status (2026-12-20)

- RESOLVED (finding): `fire::acts::hazard_fires` no longer lights a place whose hazard fire has burnt out (`BurningPlace::burning_at`).
- OPEN: items 2-8, 10-14.

## Integration v2 fixer status (2026-12-21, we-links attempt 1)

- PARTLY RESOLVED: item 2 - `hazards::harm_step` no longer builds a flat-grassland site or a no-weather source. Scene start copies the settlement's own `SiteState.hazard_site` (else `site_of` over the planet model, as the daily step does), the daily step's settlement disc (`we_sim::hazards::sim_footprint_km` of the residents) and day length, and the weather oracle's hourly rows of the scene's day. Harm uses the daily step's site-scoped dice (`we_sim::hazards::site_dice`), so a person in a scene gets the same collapse, death or wound the day would give (test `scene_harm_is_the_daily_harm_of_the_same_event`). If the site has no hazard facts, harm is skipped with the gap `hazards.no_site`; if the scene has no building (`HazardScene.building`, the building class and roof class of its place), harm is skipped with the gap `hazards.no_building` (DECISIONS 29). If there is no weather oracle, the scene records `hazards.no_weather`; no scene harm rule reads weather, so harm still runs. Still open: `scene_resolve` takes a whole `SettlementCtx` but never reads its tables, weather, day length, tech, people or hearths, so a narrower scene entry is still wanted. Besides the ledger, the window and the actors, that entry must keep the site's surface gravity (`Site.g_m_s2`: the ash collapse share of `Sap` and `RcOld` roofs depends on it), the settlement's places with their building and roof classes, the settlement disc (`settle_km`), the dice and the params: more than item 2 first asked for.
- OPEN: items 4, 6, 7, 8 and 14 need upstream data (a weapon record by item spec, a deafness condition, wall and door losses by building type, a species hand count, and air pressure on `EnvPoint`).
- NEW 15. **we-contracts: one perception config.** `LinkConfig` now carries `perception: we_perception::PerceptionConfig` and `rumor: we_perception::RumorConfig` (s08 8.6, serde default), which `attend` and the knowledge link read. `we_contracts::config::WorldConfig.perception` is a different struct that we-links never reads. Please either connect it to these configs or remove it, so there is one source of truth. `KnowledgeConfig` lives in the world's ledger (`Ledger::with_config`), not in the scene glue.

## Integration v2 fixer status (2026-12-21, we-links attempt 2): answers to requests/we-world.md

- DONE (we-world pass 2): `LinkRegistry::percepts_of(&Scene)` and `registry::percepts_of(&Scene)` give the percepts of the perceive point without touching the caller's scene. The sense and perceive hooks still take `&mut Scene` (wake rolls, attention), so the copy now happens inside we-links instead of at we-world scene.rs:1121. Test `percepts_of_reads_the_perceive_point_and_leaves_the_scene_alone`. we-world can drop its probe clone and call this.
- DONE (we-world pass 4, first half): `SceneItem::from_item(&we_contracts::items::Item, holder)` maps id, spec, kind, mass, state, grips, holder, slot, worn, place position, soak (when wet), the weapon key and the torch flag. Test `a_scene_item_is_built_from_a_world_item`. we-world `load_gear` can use it. Still open: the scene-end fold-back of scene items into the world item registry.
- DONE (we-world item 4, first half): `population::actor_of(st, or, pid, pos, first) -> Result<(SceneActor, Option<Gap>), ActorError>` (the gap `world.dispatch.species` since chunk r1-species-profile, which also fills the hands of the species and the standing) builds the actor from the stored body profile, the body's posture, sleep, pain, needs, life, consciousness, blood loss and wounds, blood alcohol and sleep debt (`sleep_debt_h`), the occupation, the mind's skill sheet, the languages and the fear state of the stored fear at `first`, the actor's first moment (`population::felt_fear`); the body is read at `st.now`. The sleep phase (`BodyScene::asleep_min`) is filled by `population::load_sleep`, which the host calls once the actors are in the scene: we-world does so at the open, at `admit` and after each body step (test `a_drunk_and_sleepless_sleeper_is_harder_to_wake`). An unknown person, one without a body and an unreadable skill sheet are errors: nobody enters a scene with invented skills, so the former gap `links.actor.skill_sheet` is gone. It is the only loader: we-world `Engine::load_actor` calls it for the cast at the open and for a newcomer. Tests `a_scene_actor_is_built_from_a_world_person`, `a_refused_skill_sheet_is_an_error_not_an_actor_without_skills`, `an_actor_brings_the_stored_fear_of_its_first_moment`. The walk, run and swim speeds are left None on purpose, because they need the ground, the light and the posture of the scene; the host reads them there (we-world `Engine::load_speeds`). Still open: folding the scene body state back into `we_body::Body` at close. Today that goes only through `Scene.effects`, and a direct fold-back would apply wounds twice unless we-world stops applying the wound effects.
- `hazards::harm_step` now records the gap `hazards.no_settle` when a host sets the site facts without the settlement figures, instead of silently using a one-resident disc and a 24 h day (test `a_host_set_site_without_settlement_figures_is_a_gap`).

## Integration v3 round 1 status (2026-12-21, chunk r1-fight-ports)

Merged into main in aa372aa (2026-12-25): item 3 (REQ-LINKS-3) is RESOLVED; `wecargo test --workspace --no-fail-fast` on the merged tree: 3276 passed, 0 failed, 3 ignored.

- RESOLVED: item 3. The hook is `FightPorts::morale(state, actor, events, rng)` (we-contracts); `ScenePorts::morale` keeps the w2 3.11 person
  rule (fear_intensity, MoraleEventKind, Traits from we-mind, which we-fight may not depend on) and now draws its save on the stream the fight
  passes (`ScenePorts.stream` is gone). Creatures fall back to the kernel rule, which now also reads the moment's events.
  `self_wounded` takes `we_body::bleeding::wound_lethality` with the fighter's own blood volume, and the severity table only for a wound that
  cannot be judged, and as the floor of a burn or a frostbite (test `a_burn_that_does_not_bleed_frightens`). A newcomer's old wounds are noted with
  `body::join` (tests `the_old_wounds_of_a_newcomer_are_not_new`, and `the_wounds_of_an_admitted_person_are_no_new_wounds` in we-world).
  The rule is tested by `own_wounds_frighten_by_the_body_physics_and_the_table_is_the_fallback`. The morale port and the scene fear step share the rule,
  `body::worst_new_lethality` (tests `a_closed_bruise_frightens_nobody_and_a_mortal_wound_does`, `the_worst_new_wound_is_judged_by_the_body_physics`).
- Fight gap events are recorded as scene gaps with their code and subject (test `a_gap_of_the_fight_reaches_the_scene_with_its_code_and_fighter`).
  we-world passes every scene gap on to the world gap ledger (`Engine::log_link_gaps`), so they outlive the scene.
- RESOLVED: an ally who faints or dies outside the fight, or after the fear phase of a moment, frightens his side in the next moment, once
  (tests `an_ally_who_falls_outside_the_fight_frightens_his_side_once`, `a_comrade_who_falls_after_the_fear_phase_counts_in_the_next_moment_only`).
- RESOLVED: a hold out of reach ends by the fight's release rule (test `a_captive_is_free_when_his_holder_leaves`).

## Integration v3 round 1 status (2026-12-24, chunk r1-species-profile)

Merged into main in ecf94a8 (2026-12-25): the persuader of requests/we-society.md item 4 (REQ-SOC-4-6-11) is RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3439 passed, 0 failed, 3 ignored, goldens included.
The goldens this chunk moved were re-derived in 85b78f1 (reasons in BLESS_LOG.md). What is marked OPEN below stays open.
Decision and deviations: DECISIONS.md 41.

- DONE (requests/we-society.md item 4): `social::ChecksPersuader` is the real persuader of a group address. It runs the
  we-checks `persuade` (p6 3.16) per listener with the check sheets of both sides, the listener's trust and the scene dice.
  If the sheet of the speaker or of a reached listener cannot be built, the action is refused with the gap `society.address.sheet` (`society.address.check` when the
  check rejects its input; no scene input is known to reach that one, so it has no scene test). Tests in
  `tests::t_people`: `the_persuader_is_the_we_checks_persuasion_check`,
  `heartening_in_a_scene_uses_the_speakers_persuasion_skill`, `an_address_without_a_usable_sheet_is_refused_with_a_gap`.
- DONE: the crowd ground uses each listener's own conformity trait (a creature counts as T 50, gap
  `society.address.no_traits`), a sleeper is not reached, and Incite's trust +2 is a tie change. When no words can pass, the
  outcome is `AddressOutcome::NoWords` and the reason `PortFail::NoWords`; a mute speaker gives no public event. Tests in
  `social::tests`, listed in DECISIONS.md 41.
- DONE: the status ground is `we_society::status::weight` over job, income and rank of the scene actor (gap
  `society.address.status` when it cannot be derived). `population::apply_standing` fills the three from the world person,
  in `actor_of`, its only caller; we-world seats the cast and admits later arrivals through `actor_of`. The land law that
  decides whether estates count comes from the state of the settlement (`SiteState.land_law` to `SocietyScene.land_law`; no
  state = communal; unknown = gap `society.no_land_law`). Tests: `social::tests::{job_and_income_give_the_status_ground,
  a_priest_stands_above_farmers_only_under_feudal_land_law, the_land_law_of_the_scene_moves_the_verdicts_of_an_address}`,
  `tests::t_pass2::a_scene_has_the_land_law_of_the_state_of_its_settlement`,
  `tests::t_world::a_scene_actor_is_built_from_a_world_person`. `SceneActor.command_power` is filled by `apply_standing` too (28 Dec 2026, fix/r11-links, DECISIONS 102; not built yet).
- DONE (with chunk r1-fight-ports, `Engine::log_link_gaps`): the gaps in `Scene.diag` reach the world gaps after the start, after
  every moment and at the end of the scene. Test: we-world `tests/scene.rs::the_missing_inputs_of_a_scene_are_gaps_of_the_world`.
- DONE: we-world reads `ActionResult.public` and `Delegate::Speech` of every link action (`Engine::apply_link`), so a group
  address is seen and heard. Test: we-world `scene::link_tests::a_group_address_is_heard_and_seen_in_the_world`.
- DONE: a link that fails at the end of a scene, also in the rollback of a scene that did not open, is the gap `scene_end` with
  the link and its error as the subject. Tests: `tests::t_registry::{scene_end_runs_all_and_returns_first_error,
  scene_start_failure_rolls_back_only_started_links}`.
- OPEN: `social::address_form` (w2 section 4) has no caller outside tests, so no title or polite form appears in a running world,
  and `SceneActor.kin`, which only it reads, has no reader in a running world. Needed: we-world fills `SeenEntity.address` (w3 section 2, only
  if not the default form) from it.
- OPEN: `social::apply_order` still reaches a sleeping recipient; an address does not.
- CHANGED: `SocietyScene::refusals` is keyed by (speaker, hearer, `AddressKind`), so another speaker or another kind of address
  starts from 0. Each earlier refusal costs the p6 repeat penalty. A speech barrier is not counted, and an agreement keeps
  the count. The count lasts for the scene. Tests: `refusals_are_counted_per_speaker_hearer_and_kind`,
  `only_refusals_of_the_same_address_make_it_harder`, `a_speech_barrier_is_not_a_refusal`,
  `society_scene_with_refusals_round_trips`.
- CONSEQUENCE: the new key changes the saved scene, so the we-world `SNAPSHOT_FORMAT` goes from 9 to 10. The number is inside the snapshot and refuses an older save as a version mismatch (we-cli exit 3). Tests:
  we-world `engine::tests::a_snapshot_from_before_the_species_profiles_is_a_version_mismatch`,
  `tests/persist.rs::a_save_with_the_old_refusal_counts_is_a_version_mismatch`. Goldens that store an engine fingerprint move.
- Limits: the rejected grounds and the attitude shift that p6 returns are not kept.
- PARTLY: item 8. The new `SpeciesProfile` fields hold a manipulator grade, not a hand count. One rule
  (`we_sim::action::hands_of`, re-exported by `population`) gives no hands below grip 0.25 and two from there on, for the
  species gate of we-world (`dispatch::species_caps`), the world verbs, the scene actors and
  `WorldActionContext::species_hands`. Still OPEN: a hand count in `SpeciesProfile` (s03 3.30). The other open items are not part of this chunk.

## r1-space-place-graph status (2026-12-25)

- RESOLVED (merge 12f998f; space-place-graph#32; requests/we-space.md 8; DECISIONS.md 69): `apply_draw` and `apply_stow` (touch.rs) take the seconds
  of the actor's body from the body table (`we_body::timing::item_seconds`; stow = 1.5 times draw). The host puts them on the
  intent (`Intent.hands`, `timing::HandSeconds`); without them the action is refused with the gap `hands.draw_s` or
  `hands.stow_s`. `LinkConfig.draw_s` is deleted. Tests: `poor_hands_draw_and_stow_slower`,
  `a_draw_without_the_seconds_of_the_hands_is_refused_with_a_gap`, we-world `cold_hands_draw_and_stow_slower_in_a_scene`.
  Known limit: the resolve order (`stage::action_kind`) still takes the belt for every draw.
