# Upstream requests from we-body

1. **we-contracts `BodyEnv`: add `water_clean: Option<bool>`** (s06 3.26 step 2: wounds in water get dirty_water
   unless the water is clean). Until then we-body marks every wound immersed in any water as dirty.
2. **we-contracts `BodyEnv` (or a sibling `MoveEnv`): add `lux`, `slope`, ground surface** so locomotion
   (`we_body::locomotion::MoveEnv`) can be filled from the environment instead of the caller.
3. we-checks `Judge::attack`: defender-side disadvantage. Worked around: `we_body::body::strike` asks the kernel for the attack without a defence and rolls the dodge/parry itself (key `key.sub("def")`, the kernel's own key) with the disadvantage, comparing by `opposed()`. A native `AttackOpts` defence-disadvantage field would still be cleaner (the sealed AttackRecord then says hit for a blow the wrapper's defence stopped).
4. **we-checks `actor::Wound`: optional `healed` (0..1) and `tourniquet` fields.** we-body bakes healing progress and
   tourniquet limb loss into the Actor sheet's body attributes (`we_body::caps::bake`) so that
   `capacities(sheet) == Body::caps()`; native fields would remove the baking.
5. **we-contracts `BodyEventKind` is narrower than s06 2** (no HeatExhaustion, InfectionCleared, Fever/Sepsis add_c,
   LimbThreat/LimbLost, Frostbite, ReleasedHold...). we-body defines its own `types::BodyEventKind`; a mapping or a wider
   contract enum is needed when events cross crates.
6. **Two `WoundId` types** (`we_checks::ids::WoundId` and `we_contracts::keys::WoundId`): we-body uses the checks one
   and converts via `.0`. One shared id would be cleaner.
7. **SpeciesId for fauna:** `we_body::animals::fauna` keys species by name (String); a constructor for
   `we_contracts::keys::SpeciesId` from a name would let it return `BTreeMap<SpeciesId, AnimalSpecies>` as the spec API says.
8. Root workspace: `libm` is an unused workspace dependency (warning only).
9. **Workspace dependency for RON or TOML** (s06 8.11 data files): `BodyParams::from_json` exists; a `ron` or `toml` workspace dependency would allow the hand-edited formats.
   Worked around in pass 3: `we_body::toml_lite` (a dependency-free TOML subset reader/writer) backs `BodyParams::{from_toml, to_toml}` and `illness::illnesses_from_toml`. A real `toml`/`ron` dependency would still be preferable for full-spec parsing (dates, multi-line strings); lower priority now.
10. **we-contracts `FightPorts::aid` takes `ActorSheet`s, we-body's `Body::aid_by` takes a we-checks `Actor` helper plus the patient `Body`**: the fight crate needs an adapter (or the port should take the patient body).

Pass 4 update: RON is now covered locally as well, by crates/we-body/src/ron_lite.rs (a subset reader and writer, BodyParams::{from_ron, to_ron}, illness::illnesses_from_ron). The ron/toml workspace dependency (item 9) is now optional, needed only for full-format fidelity. A hold breaking partway through a step is now handled by care::step_pair, so that item needs nothing upstream.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 8 - the unused workspace `libm` warning is gone.
- OPEN: items 1-7, 9, 10 - not implemented; workarounds stay.
- NOTE (integration finding): `Body::pain` is 0..100 while we-world read it as 0..1 (every thirsty person was "severely hurt"); first fixed on the we-world side with `observe::pain01`. That function was removed in chunk r1-dead-won: the one conversion to 0..1 is now `we_body::pain::pain01`, shared by we-body `signs`, we-links and we-world. A doc line on the field already says 0..100; a typed scale would prevent a repeat.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `BodyEnv.water_clean: Option<bool>`; a wound in water gets dirty_water only when the water is not known clean (test `wounds_in_clean_water_stay_clean`).
- RESOLVED: item 3 - `we_checks::combat::AttackOpts.defense_disadvantage`; `body::strike` no longer rolls the melee defence itself (the sealed record keeps the defence); missiles still turn it into attacker advantage (owner rule).
- NOTE: `care::hold_in_water` is now called by the world scene for every hold (its NotInWater / HolderCannotAct / TooHeavy reasons become `hold_failed{cause}`); `Body::hold_in_water` stays the raw setter.
- OPEN: items 2, 4, 5, 6 (two WoundId types), 7, 9, 10.

## Integration round 3 status (2026-12-20)

- RESOLVED: item 6 - one `WoundId` type for the workspace (`we_core::id::WoundId`; `we_checks::ids::WoundId` and `we_contracts::keys::WoundId` re-export it, the derivations are the `we_checks::WoundIds` trait); `types::Wound` -> contract wound no longer converts the id.
- NOTE: item 8 - `libm` is used by we-core (`we_core::math`), so the workspace dependency stays; the build has no warnings.
- NEW: `Reserves::{felt_dehydration_pct, drink_to_satiety_ml, owed_kcal, owed_water_ml}`, `NeedsView.felt_water_level`, `DRINK_BOUT_MAX_ML`.
- OPEN: items 2, 4, 5, 7, 9, 10.

## Integration v2 status (2026-12-20, we-body fixer)

- NEW (T1): `Body::sync_mass`, called at the end of every `Body::step` and by `grow_to`: `phys.mass_kg`, `profile.kg`,
  `effort.mass_kg` (W'0 scaled with the mass) and `profile.fat_frac` follow `needs.reserves` (test
  `the_physical_body_follows_the_ledger_mass`). The checks body used to keep the birth mass.
- NEW (T1): `Reserves::spend_kcal(minutes, met, extra_kcal_day)` (the exact ledger debit, per Earth minute),
  `Reserves::norm_water_ml(minutes)`, `Body::spend_kcal(minutes, &BodyAction)`. The runaway itself is in we-sim
  `daily::ration`, which fed a ration sized per local day. **Request to we-sim:** size the ration with these and
  `r.kg`, not `profile.kg`. `profile.kg` now tracks the ledger mass, so a per-kg ration on `profile.kg` would feed
  back.
- NEW (WB-07): `Body::grow_to(age)` now ages the reserves (age, cm; a child under `profile::GROWTH_END_Y` gains
  its curve growth as lean and fat, with kg0 and lean0 raised to match), tbw0, the water norm, VO2max and W'0, and phys
  (test `grow_to_ages_the_reserves_and_the_physical_body`, `a_fed_toddler_grows_along_its_curve`). **Request to
  we-sim:** call `body.grow_to(identity_age)` from the daily tick, or at birthdays. Done in we-sim: see
  the r1-body-wiring section below.
- RESOLVED (WB-08, we-body part): child water norm `water_norm_for` (Holliday-Segar under 14 y), gut intake spread
  over the step, and thirst pain on `felt_water_level` (tests `a_toddler_gets_a_childs_water_norm`,
  `watered_at_the_norm_nobody_stays_dry_or_thirsty`, `thirst_pain_follows_the_felt_thirst`). **Request to
  we-mind:** size eat portions by the eater (a share of `bmr * PAL`), not a fixed 700/900 kcal.
- NEW (we-sim 29): `Wound::fits_schema` and `DataGap::WoundRow`. A wound outside the schema neither bleeds nor
  heals, stays after the valid wounds, and `Body::step` records the gap in `Body::gaps` (test
  `a_wound_outside_the_schema_neither_bleeds_nor_heals`). **Request to we-sim:** report the gap as the w1 3.15 c
  gap. Done in we-sim: see the r1-body-wiring section below.
- NEW (we-acts-social 6, we-body part): `Body::timing_view(load_kg, env, reaction_ms, ctx, params)`. A caller times an
  action with `timing::action_seconds(kind, &body.timing_view(..), params)`; the wrapper `Body::action_seconds` was
  deleted, since only its own tests used it. The port itself is RESOLVED (merge 0b40d43): see the r1-space-place-graph section
  below.
- FIXED: the `hold_in_water` doc line sits on `hold_in_water` again (round 4 had put it on `faint_from_fight`).
- OPEN on 2026-12-20: items 2, 4, 5, 7, 9 (ron/toml is an owner decision), 10. The current list ends the
  r1-body-wiring section below.

## r1-body-wiring status (2026-12-25)

Merged into main in 8161df5 (2026-12-26): item 2 (REQ-BODY-2), item 5 (REQ-BODY-5), life:WB-07 and the world gap of we-sim 29 c
(wound rows) are RESOLVED; `wecargo test --workspace --no-fail-fast` on the merged tree: 3874 passed, 0 failed, 3 ignored,
goldens included. The goldens this chunk moved were re-derived in 63e3d21 (reasons in BLESS_LOG.md). What is marked OPEN
below stays open.

- RESOLVED: item 2 - `MoveEnv::from_body_env(&BodyEnv)` and `From<Surface> for Ground` (tests
  `body_env_sets_the_move_cost`, `body_env_cliff_has_no_speed_and_no_nan`, `body_env_unknowns_and_every_surface`).
  `Body::timing_view` takes the `MoveEnv`; we-world `pending_seconds` passes the ground and
  light of the scene (test `the_ground_and_light_of_the_scene_set_the_seconds_of_a_step`) and the carried gear as
  `load_kg` (test `carried_gear_slows_a_timed_step_but_not_hand_work`). we-world `Engine::load_speeds` uses the same
  `MoveEnv` for the walk and run speeds of the people in a scene, so slope, surface, light, age, wounds and load change
  the metres they cover (test `an_approach_covers_the_metres_of_this_body_on_this_ground`). we-links
  `ScenePorts::move_speed_m_s` walks, runs and sprints through `speed_ms` on the ground and light of the fight plus the
  worn armour (tests `ground_light_and_armour_slow_a_fighter`, `a_floor_is_easier_than_dry_earth`,
  `wounds_and_conditions_count_once_in_the_speed`). we-sim `WalkPace` does the same for the roads of a settlement. we-sim `sky::outside_body_env`
  (and `outside_body_env_ground`, with the ground it was read from), we-links `open_fight` and we-world `outside_point` fill lux, slope and surface (an unknown lux or
  slope stays None in the first three; `outside_point` without a slope is a bare world, whose
  ground is level).
  The dwelling (`sky::room`, behind `sheltered_env` and `shelter_slices`) fills only slope (level) and surface (dry):
  its lux stays None, and `from_body_env` reads an unknown lux as no slowing by darkness.
  The outdoor surface follows s09 3.16 `ground_at` over the `MOIST_H` window (`sky::outside_ground`): an unknown surface
  stays None in the BodyEnv, and rain makes mud only from `SimConfig.mud_rain_mm` (unset = the gap `env.mud_rain_mm`).
  The slope of a BodyEnv is unsigned, so it is read as uphill. we-links `travel_minutes` (and
  `start_move` through it) walks a route at `WalkPace` by the rule of the settlement roads, `we_sim::oracles::walk_minutes`:
  the ground and light outside at the site for open links, a level floor for indoor ones. A person without a known speed, or who
  cannot walk there, gets no minutes instead of a default speed (test
  `a_world_move_takes_the_road_minutes_of_the_settlement`). `WorldActionContext`, which holds these two hooks, has no
  production caller yet: only tests build it. Live moves go through `WorldOracles::road_minutes` (`GraphRoads`, set in
  we-world `engine.rs`), which uses the same `walk_minutes`.
- RESOLVED: item 5 - `types` has the total `From<&BodyEvent> for we_contracts::body::BodyEvent` and
  `From<&BodyEventKind> for we_contracts::scales::BodyEventKind`, without a catch-all arm (tests
  `every_body_event_becomes_a_valid_contract_event`, `mapped_and_contract_only_kinds_cover_the_scale`). we-world's
  body cues convert the event with it (`scene::body_event_codes`; the cause comes from the we-body event). `cause`,
  `at_s` and the IllnessId of FellIll/Recovered are not in the contract record. 34 of the 40 contract kinds come from
  a we-body event; Unconscious, IllDeath, PoisonDeath, Panic, Shaken and Hangover have no we-body kind.
- RESOLVED: WB-07 - we-sim `daily::age_body` calls `grow_to` in the daily tick, the days and the end of a fold and at the
  local midnights of Statistical sites (tests `wb07_*` in crates/we-sim/src/tests_body_wiring.rs). A refusal is the gap `sim.body.age`. `grow_to` is
  now all or nothing (test `a_refused_grow_to_changes_nothing`), stops the growth at `GROWTH_END_Y` also inside one call,
  and splits growth tissue by the change of the reference body's Deurenberg fat, so the result does not depend on how
  the years are split, except for a body that runs out of fat (tests `growth_ends_at_20_also_inside_one_call`,
  `growth_tissue_follows_the_curve_whatever_the_step`, `growth_takes_no_more_fat_than_the_body_has`). Daily ageing is
  DECISIONS.md 53.
- RESOLVED: we-sim 29 c (wound rows) - `DataGap::WoundRow` is the world gap `sim.body.wound_row`, from the daily tick for
  persons and creatures and from the scene body tick for held persons (tests `req_sim_29_*`,
  `an_unfit_wound_of_a_body_held_by_a_scene_is_a_gap_of_the_world`).
- DONE: snow older than the `MOIST_H` window. `sky::outside_ground` starts from the snowpack of the site
  (`SiteState.hazards.state.swe_mm`) and carries it over today's hours (we-sim tests
  `the_snowpack_of_the_site_decides_what_the_window_leaves_open`,
  `old_snow_and_the_decided_darkness_of_a_bare_world_slow_the_walk_outside`,
  `the_snowpack_is_carried_over_exactly_the_hours_since_the_last_stepped_day`,
  `the_snowpack_of_the_last_hour_is_the_one_the_stepper_leaves`, `the_trace_of_snow_in_a_cool_rain_never_lies`). A turn at
  local midnight, before the daily tick, steps yesterday itself (test
  `a_road_at_local_midnight_reads_the_snowpack_before_the_tick`). The gap `env.snow_cover` (`sky::SNOW_GAP`)
  remains where that state was never stepped or is stale, or where there is no hourly weather, and the window shows no
  surface but a sign of snow (frost, snow that a thaw reached, an hour without a temperature). It also remains while snow
  from before the first stepped day may lie (`HazardState::snow_unseen_mm` is not 0) and after a day without rows (test
  `snow_older_than_the_first_stepped_day_stays_undecided_until_a_thaw`; DECISIONS.md 56). Scenes on open ground report
  it (we-world tests `frost_without_snow_in_the_window_leaves_the_snow_of_a_scene_undecided`,
  `a_body_tick_in_frost_leaves_the_snow_outside_undecided`) and so do roads (`WorldOracles::road_ground_gaps`).
- DONE: in deep water a fighter swims at `SceneActor.swim_ms` (unknown = the gap `fight.swim_speed`), also
  for the `swim` move and against a current (tests `standing_water_is_waded_and_deep_water_is_swum`,
  `a_current_sweeps_who_swims_slower_than_it`). One rule tells where the water is, `SceneWater`, by the exact outline of the
  zone (test `a_ford_slows_only_who_stands_in_it`).
- OPEN, fight: an outdoor scene without an env point is fought on level dry earth, and says so with the gap
  `fight.no_ground` (test `a_fight_without_an_env_names_the_unknown_ground`). The full fix needs the host's body
  environment on `Scene`.
- OPEN, fight: it uses `BodyParams::default()`, because `Scene` does not carry the world's body constants; beasts move by
  the human locomotion model, not by `BeastInfo.speed_m_min`; the metres budget of `start_turn`, which shove and rescue
  read directly, ignores the ground.
- DONE: spent effort slows a mover once. `Body::mover_view` gives `speed_cap` without `effort_mods`, and s06
  3.6/3.7 apply `effort_speed` once (walk, run, sprint, swim, wade, crawl, drag power); `caps().speed` =
  `speed_cap * effort_speed` (test `spent_effort_slows_a_mover_once`; DECISIONS.md 59).
- RESOLVED by main (item 10): a tourniquet of the fight is no check any more (we-fight `KernelPorts::aid` rolls only for a
  bandage), so it cannot fail and still tie the limb in the world body; `Effect::Aid` carries the rolled degree.
- DONE: a wound outside the schema does not bleed (`bleeding::rate_now`, w1 3.15 c), so it no longer hides or
  makes the bleeding signs of the others (tests `a_wound_outside_the_schema_does_not_bleed`,
  `an_unfit_wound_does_not_hide_the_bleeding`, we-world `an_unfit_wound_opens_no_death_risk_scene`).
- DONE: the fight kernel reads the healing and the tourniquet of a wound (`actor_of` fills
  `Actor::wound_care`; test `a_tied_leg_carries_nobody_and_a_healed_one_runs`).
- OPEN: items 4, 7, 9 (ron/toml is an owner decision).

## Integration v3 round 1 status (2026-12-21, chunk r1-fight-records)

Merged into main in 2220bec (2026-12-25): item 10 (REQ-BODY-10) is RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3493 passed, 0 failed, 3 ignored, goldens included.
What is marked OPEN below stays open.

- RESOLVED: item 10 (REQ-BODY-10), except the pressing time of the aid and the source of the aid items ("Still open" and "OPEN"
  below). The port signature is unchanged: the scene holds the fighters' sheets, not their bodies, and we-fight (layer 2) cannot
  see we-body. Instead, we-fight `KernelPorts::aid` now follows the `Body::aid_by` rule, and we-links `ScenePorts::aid` delegates to it. The helper is the we-checks actor of his sheet and must be able to
  act. It takes the worst bleeder (`aid_target`). A bandage uses the helper's surgery check with an improvised tool and
  `bandage_bleed_factor` of the wound's severity and the degree, the one rule for sheet and body. A tourniquet covers the whole limb. Press uses `PRESS_FACTOR`.
  Both are in `we_checks::combat` (we-body `bleeding` re-exports them).
  we-fight `rescue::aid` then sends `Effect::Aid` only for the treated wound, so the world's `Body::aid` treats the
  same wound. Tests: we-fight `the_kernel_aid_is_the_aid_rule_of_the_body`, we-links `scene_aid_follows_the_body_rule` and
  `a_fight_bandage_sends_the_aid_of_the_treated_wound_only`.
  The check follows the check rules of the scene's world, as the blows do (test
  `the_aid_of_a_scene_uses_the_check_rules_of_its_world`).
  Still open: a fight aid takes one moment. `Body::aid_by` presses the wound for `seconds` first (60 s for a bandage, 30 s for a
  tourniquet); the fight does not, and the helper's hands are not busy for that time. Until the aid the wound bleeds freely in the
  world's body tick (deviation, DECISIONS.md 42, s06 3.13). It needs an aid that lasts over several moments.
  The rolled degree goes with the aid (`AidResult.degree`, `Effect::Aid { degree }`), so the world's body applies the
  factor the fight's sheet has. Tests: we-fight `the_degree_of_an_aid_reaches_the_effect_and_the_sheet`, we-sim
  `a_bandage_slows_the_body_by_the_degree_rolled`, `effects::aid_tests::a_bandage_leaves_the_share_of_its_degree`,
  `ports::tests::the_aid_hook_passes_on_the_rolled_degree`, and through the engine we-world
  `a_fight_bandage_slows_the_same_wound_in_the_body_and_in_the_fight` (crates/we-world/src/scene.rs). An aid the body refuses (no such wound, a tourniquet off a
  limb) is reported as `SimEvent::Routed`, not `Applied`, and is the gap `sim.effects.aid` (`effects::aid_tests::an_aid_the_body_refuses_is_not_applied`).
  `Effect::Wound` carries the id the wound has on the fight's sheet (`WoundSpec.id`), so an aid in the moment of the blow reaches it in
  the world's body; before, the body numbered the wound itself and refused the aid. Tests: we-contracts `a_wound_carries_the_id_its_source_gave`,
  we-fight `a_wound_effect_carries_the_id_of_the_wound_on_the_sheet` and
  `an_aid_of_a_wound_struck_in_the_same_moment_names_the_id_of_its_wound_effect`, we-sim `a_bandage_reaches_a_wound_of_the_same_batch` and
  `a_new_wound_never_replaces_another`, we-world `a_fight_bandage_reaches_a_wound_struck_in_the_same_moment`.
  RESOLVED (merge 12f998f; fight-records#41): a hazard wound of a scene goes out under the id of its row on the scene's sheet too (we-links
  `hazards::hazard_wound_id` in `harm_step`), so an aid of it before the sheets follow the body again reaches it. Tests: we-links
  `scene_harm_is_the_daily_harm_of_the_same_event` and `a_wound_without_expected_lethality_counts_for_a_panic`, we-world
  `a_press_reaches_the_wound_a_hazard_gave_in_the_scene`.
  OPEN: nothing in the running world gives a person a bandage or a tourniquet, so a fight aid needs an item supplied from outside; until
  then the aid path of a fight runs only in tests. we-links `fight::sync_gear` takes an item as one only when its spec is exactly
  `bandage` or `tourniquet`, and without one `rescue::aid` answers `no_item`. World items come from two places. we-sim
  `gear::materialize_items` makes only rows of `gear::CATALOG`, which has neither (a `bandage` counted in a person's stock is the gap
  `sim.gear.no_reference_mass` and becomes no item). `Effect::ItemMade` makes the products of acts, and no act has either as its product:
  in the we-acts and we-acts-material data the two words are only verbs, wound states, names and tags of things an act can use, and
  optional materials. Wanted: a catalogue row for each, with a sourced mass, and a source that gives them to people (stock, kit or a craft recipe). Test wanted: a we-world fight in which a helper
  dresses a wound with an item he got that way, not one the test put into the scene.

## Integration v3 round 1 status (2026-12-24, chunk r1-species-profile)

- OPEN (new; requests/we-sim.md 41): `profile::make_profile` and `BodyProfile::grow` need a species body reference (typical
  adult mass from `SpeciesProfile.mass_kg`, a height or build rule, maturity and lifespan), stored in `BodyProfile` so that
  growth uses it. Today the anthropometry is the human curve only, so we-sim `add_person_at` cannot give a native species
  its own mass. Scaling `PopulationParams.bmi_k` is not a substitute, because it keeps the human height.

## r1-space-place-graph status (2026-12-25)

- RESOLVED (merge 0b40d43): the `BodyTiming` port of we-acts-social 6 (`timing::timed_seconds`; DECISIONS.md 64), `Body::hold_limits` and
  `timing::item_seconds` for we-space 7 and 8, and hand work counts the cold once (`TimingView::fine_hands` = `caps.fine`;
  DECISIONS.md 62).
