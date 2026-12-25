# Requests from we-fight (wave 2)

Upstream API changes we-fight would like. Each has a local workaround already in place.

## we-contracts (fight.rs, scales.rs)

1. **FightStatus has no Fainted or Grabbed.** s10 2.8 lists both. Workaround: sheet conditions
   "fainted", "unconscious" and "grabbed" (see we_fight::ops::cond). Request: add FightStatus::Fainted,
   or document these condition keys as the contract.
2. **CombatantInfo has no hunger, diet or species card** (s10 2.8 FighterInfo: hungry, eats, species_card).
   Workaround: FightCtx.beasts: BTreeMap<ActorId, BeastDrive{hungry, eats: {Sapient | Species}}>.
3. **FightArena has no body_r_m, and FightPlace has no surface.** Workaround: FightCtx.body_r_m and
   FightCtx.surfaces. FightPlace.line is a segment (Xy, Xy), while s10 has Option<SideId>, so breach takes
   "enemy line members" to mean able enemies within the breacher's reach of the end point.
4. **passive_attention(observer, signal: f64, env)**: the meaning of the f64 is not defined.
   we-fight passes the distance in metres and handles occlusion itself (a rear contact counts as unseen).
   Request: a Signal struct {distance_m, size_m, occluded, source_db, ambient_db}.
5. **env_advance gets no statuses or position**, so the port cannot tell that a body is Under. Effort goes
   in as MET (FightParams.met_*), and Under/surfaced are handled in the resolver. Request: a PlaceEnv
   {body_env, statuses, posture}, plus BodyEnvEventKind::{Under, Surfaced}.
6. **morale has no Stream**, so a port that wants dice must key its own. KernelPorts keeps a stream for this.
7. **FightEvent has no op list.** The ops come back next to the events in MomentResult.ops, and
   we_fight::apply(st, ops, ports) replays them.
8. **WeaponRecord has no range_m, contact_cm2 or skill.** Workaround (pass 2): FightCtx.ranged
   (WeaponKey -> RangedSpec{range_m, max_range_m}, filled by KernelPorts::ranged_specs from the we-checks
   catalogue). reach_m stays the longest strike distance; a missile weapon does not engage (free strikes and
   breach lines use arm reach) and a point-blank shot takes FightParams.point_blank_disadvantage.
9. **FightItem has no wet_mass_kg and no consumed flag.** Workaround (pass 2): FightCtx.wet_mass_kg, used
   for drag loads while the body is in water. A consumed aid item is
   removed (Op::ItemGone).
10. **Effect::Move needs a world PlaceId.** Workaround (pass 2): FightCtx.world_place; when set, every
    changed arena point emits Effect::Move{who, Location{place, pos}}. Request: FightArena.place. Effects emitted: Wound, Posture, Grab, Forced, Surrender, Aid.

## we-checks

11. **AttackOpts has no defender-side disadvantage.** s10 5.5.6 gives a defense on the flank one
    disadvantage. StrikeSpec.defense_disadvantage is filled, but KernelPorts cannot pass it on.
    Request: AttackOpts.defense_disadvantage. Workaround (pass 2): KernelPorts adds it to the attacker's
    advantage count.

## Pass 2 additions

12. **BodyEnvEventKind handling.** we-fight now maps ColdShock/Gasp (event cold_shock, reaction lost),
    HandsNumb/ReleasedGrip (event hands_numb, grab released) and Hypothermia/Heatstroke (event body_strain).
    KernelPorts.env_advance emits ColdShock on entry into water below 15 C, OutOfWater on leaving, and
    Hypothermia when a step from a normal core ends below 35 C. It remembers immersion with an "immersed"
    sheet condition. Request: carry core temperature and immersion time on ActorSheet (or a body state
    handle in env_advance) so that cooling accumulates across moments.

## Pass 3 additions

13. **Body state carried on sheet memo conditions (workaround for items 5 and 12).** KernelPorts.env_advance
    now carries core temperature (`core_c`), shivering reserve (`shiver_reserve`), immersion seconds
    (`immersed`), held-breath seconds (`breath_held`) and the hands-numb mark (`hands_numb`) as sheet
    conditions whose `until_s` holds the value, not an expiry. Cooling now composes across moments
    through we-checks cold_state from_state. The resolver passes a transient `head_under` condition when
    the actor is Under and strips it from the returned sheet. Breath-hold is 60 s, 15 s in the cold-shock
    window, halved above 4 MET and 0 when unconscious. Past it come Aspirate, then Faint after 30 s more,
    then Drowned after 180 s more. Core below 30 C gives Faint and below 24 C gives Death. Hands go numb
    after 300 + 60*T s in water below 15 C. All of these values are [unverified].
    Request: add `core_c`, `shiver_reserve`, `immersed_s` and `breath_held_s` (or one opaque body-state
    blob) to ActorSheet, and statuses and posture to env_advance. A layer that prunes conditions by
    `until_s` would reset these memos.
14. **New fight codes**: `aspirated` (Aspirate costs the reaction) and `woke` (Woke clears Fainted). There
    are 69 codes now.


## 15. (pass 4) Body-port markers and death that sticks

- The fight passes two transient sheet markers to `env_advance`: `head_under` (the actor is Under in water) and `airway_shut` (a holder keeps a body hold on a captive who is prone or held from behind, which is a [NEW] choke). The port removes both from the sheet it returns. A real contract field, such as `env_advance(.., airway: Airway{Open, Water, Compressed})`, would replace them.
- A body-port `Death` (cold, heat, asphyxia) has no FightStatus. The fight records it as the sheet condition `dead` and sets `Out`. Asking for `FightStatus::Dead` (or for `vital_status` to read the port's own death) would remove this workaround.
- The heat balance in KernelPorts is local to we-fight, a one-node Gagge-style model in `kernel::heat_balance`. we-checks has a cold model but no heat model. Asking we-checks for `heat_state(body, HeatExposure{air_c, rh, wind, radiant_w_m2, clo, met, hours, start_c})` to mirror `cold_state`.
- New fight code `choked` (70 codes now). Body events now carry a `cause` (`heat` or `asphyxia`), which the `fainted` and `died` events pass on in `data.cause`.

## Pass 5 (review fixes)

- The `dead` sheet condition is now read as VitalStatus::Dead by the fight's `vital()` and by KernelPorts::vital_status, so a body-port or shock death is reported once and counted as killed. A ShockEffect::Dead save now kills (cond `dead` + Out + `died{cause: shock}`). Request (unchanged): FightStatus::Dead or a contract-level death marker.
- FightPlace.line is a segment, so "gap of an enemy line" is read as: some able enemy stands within its own engagement reach of the segment (or, with no segment, of the gap rim); otherwise `breach_blocked{not_enemy_line}`. RearContact.of is limited to those line members. Request: FightPlace.line_side: Option<SideId>.
- FightItem still has no `consumed` flag: FightCtx.reusable (a set of ItemId) lists aid items that are not consumed; the others are removed after a successful aid. Request: FightItem.consumed.

## Integration round 1 status (2026-12-20)

- OPEN: nothing in this file was implemented upstream in this round; every local workaround named above is still in place and still needed.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 (Fainted) and item 15 (death that sticks) - `FightStatus::Fainted` and `FightStatus::Dead` exist; every faint / wake / death op now sets the status as well as the sheet condition; `FightState::active` drops Dead; predicates read both. Tests check the statuses.
- RESOLVED: item 11 - `AttackOpts.defense_disadvantage`; the kernel passes the flank disadvantage to the defender roll (no more attacker-advantage workaround); test `defence_disadvantage_weakens_the_defenders_roll`.
- OPEN: item 1 (Grabbed status: grabs still live in `FightState.grabs`), items 2-10, 12-14.

## Integration round 3 status (2026-12-20)

- RESOLVED: item 1 (Grabbed) - `FightStatus::Grabbed`; a body hold sets it on the target and `Op::Release` clears it when the last body hold ends (also for numb hands); `predicates::held` reads it. Test in `grapple_cases`.
- OPEN: items 2-10, 12-14.

## Integration round 4 status (2026-12-20)

Checked against the tree (integration v2). Contract lines are crates/we-contracts/src/fight.rs.

- RESOLVED: item 3. FightArena.body_r_m (fight.rs:146) is read at movement.rs:187 (approach stops at 2 body radii)
  and grapple.rs:152. FightPlace.surface (fight.rs:129) is read at shove.rs:115 (edge fall surface; test
  `edge_fall_lands_on_the_place_surface`). FightPlace.line_side (fight.rs:126, the pass 5 request) is read at
  movement.rs:234 (test `breach_needs_an_enemy_line`). FightCtx.body_r_m and FightCtx.surfaces are gone
  (ctx.rs:81-91).
- RESOLVED: item 9 and the pass 5 `consumed` request. FightItem.wet_mass_kg (fight.rs:240) is read at rescue.rs:50
  (drag load in water, test `wet_mass_weighs_in_water_only`). FightItem.consumed (fight.rs:243) is read at rescue.rs:169 (test
  `reusable_aid_item_stays`). FightCtx.wet_mass_kg and the pass 5 FightCtx.reusable set are gone; FightItem.consumed
  replaced FightCtx.reusable.
- RESOLVED: item 10. FightArena.place (fight.rs:143) feeds effect_of at resolve.rs:62 (Effect::Move, test
  `world_place_emits_moves`). FightCtx.world_place is gone.
- OPEN: items 2, 4-8, 12-14.
  - Item 4 also covers s10 5.5 step 4 (finding SPEC5-03): strike.rs:26-28 still treats every rear strike as unaware,
    and kernel.rs:403 still uses SIGNAL_SIZE_M = 1.7 with no sound. The port has only `signal: f64`, so the resolver
    cannot pass occluded = rear, the attacker's height or the blow's sound level. Request (we-contracts):
    `FightPorts::passive_attention(&self, observer, signal: &FightSignal, env)` with
    `FightSignal { distance_m, size_m, occluded, source_db: Option<f64>, ambient_db: Option<f64> }`, plus a blow sound
    level (FightEnv.sound_db or FightParams.blow_db [unverified]). Until then the early `rear => false` stays.
    Dropping it before then would make rear attackers visible.
  - Morale mods (we-links request 3, finding REQ-LINKS-3): not done. The w2 3.11 morale rule needs we-mind
    (fear_intensity, MoraleEventKind, Traits), and ARCHITECTURE.md:189 limits we-fight to contracts and checks
    (layer 2, while we-mind is layer 3). So the rule cannot move into KernelPorts::morale. In the intended design
    (ARCHITECTURE.md:214), FightPorts::morale is the hook and we-links implements it. A contract-level
    `MoraleMods`, or passing the fight's events with a stream (item 6), would be a we-contracts change.

## Integration v3 round 1 status (2026-12-21, chunk r1-fight-ports)

One FightPorts change in we-contracts, implemented in we-fight (kernel, stub, resolver) and we-links in the same commit. See DECISIONS.md 25-26.

- RESOLVED: item 4 and the port and resolver half of SPEC5-03. `passive_attention(observer, &FightSignal{distance_m, size_m, occluded, source_db, ambient_db}, env)`;
  `FightEnv.blow_db` / `FightEnv.ambient_db`. strike.rs no longer returns early for a rear attacker: the rear is an occluded signal
  with the blow's sound, and the size is the attacker's height (SIGNAL_SIZE_M is gone). Test `a_loud_rear_blow_is_noticed_and_a_silent_one_is_not`.
  Its end checks that the resolver passes the other fighter's height as the size. A body hold between the two counts as touch when there are no
  percepts (test `a_hold_gives_a_silent_rear_attacker_away`).
- RESOLVED: SPEC5-03, scene half. we-links gives the resolver the w3 3.6.6 notice rule as `FightCtx.percepts` (`fight::notices` through
  `scene_ctx`). `perception::pass` sees all round, so `notices` applies the visual field itself. Tests `a_scene_fighter_notices_by_sight_or_touch_only`,
  `a_hold_and_the_last_blow_are_felt_from_behind` and `a_hold_is_felt_from_behind_before_the_scene_has_percepts` (we-links fight.rs).
- RESOLVED: item 5. `env_advance(sheet, &PlaceEnv{body_env, statuses, posture, airway}, ..)`, `Airway{Open, Water, Compressed}`, and
  `BodyEnvEventKind::{Under, Surfaced}`: the port sinks an unconscious body lying in water and surfaces an Under body out of the water.
  Test `fainted_body_in_water_sinks_under_and_surfaces_out_of_it` (0.8 m, so it depends on the posture). The resolver
  passes lying for a prone, fainted, unconscious or bled-out body and the kernel port reads `place.posture` (tests
  `an_unconscious_body_lies_for_the_body_port`, `the_posture_of_the_place_decides_whether_the_water_covers_the_face`).
- RESOLVED: breath in water has one owner. `KernelPorts.water_breath_elsewhere` is filled from `SceneActor.world_body` (tests
  `the_fight_neither_sinks_nor_drowns_a_fighter_with_a_world_body` in we-links, `a_body_held_up_in_deep_water_is_neither_sunk_nor_drowned_by_the_fight` in we-world).
- RESOLVED: a dive or a shove under reaches the world body (`BodyAction.head_under` through `upkeep::put_under`). It ends by the diver's own move up or when
  his breath runs out (tests `a_dive_takes_the_world_body_under_until_he_floats_up` and `a_swimmer_shoved_under_comes_up_when_his_breath_runs_out` in
  we-world upkeep.rs, `the_body_tick_takes_a_fighter_under_water_and_up_again` in scene.rs). A shove lands in the water of the scene without a
  fight place (tests `water_without_a_water_place_takes_a_shoved_body_in` in we-fight shove.rs, `a_shove_in_the_water_of_the_scene_takes_the_head_under`
  in we-links fight.rs).
- RESOLVED: a current of unknown direction keeps its speed (`FightWater.undirected_ms`): it sweeps nobody and gives the gap
  `fight.water.flow_to` (test `a_river_of_unknown_direction_is_a_gap_and_carries_nobody` in we-links fight.rs).
- RESOLVED: blood has one owner. `KernelPorts.blood_elsewhere` is filled from `SceneActor.world_body` too (tests
  `a_fighter_with_a_world_body_does_not_bleed_to_death_in_the_fight` in we-links, `a_tended_wound_does_not_bleed_a_fighter_to_death` and
  `a_death_of_blood_loss_in_the_fight_is_the_world_bodys_own` in we-world scene.rs).
- RESOLVED: item 6 (and we-links request 3). `morale(state, actor, events, rng)`; KernelPorts has no stream of its own, and its creature rule
  counts the moment's fallen allies (test `kernel_morale_reads_the_moments_events_and_its_stream`); the w2 3.11 person rule lives in
  we-links `ScenePorts::morale` and draws on the given stream (test `scene_morale_draws_on_the_stream_the_fight_gives`). That the resolver passes
  the moment's events and a stream per actor and moment: `resolver_gives_morale_the_moments_events_and_a_stream_per_actor_and_moment`.
- DECIDED: item 7. No op list on FightEvent; `MomentResult.ops` stays (DECISIONS.md 25).
- RESOLVED: items 12, 13 and 15 (markers and death). `ActorSheet.body: BodyState{core_c, shiver_reserve, immersed_s, breath_held_s,
  hands_numb_at_s, aspirated, choke_out_s, sank_unconscious}` replaces the memo conditions; `PlaceEnv.airway` replaces the `head_under` / `airway_shut` markers;
  the `dead` condition is gone (FightStatus::Dead only). we-links `run_moment` marks the scene actor dead (`alive = false`)
  for any fight death (`predicates::alive`: Dead, Drowned or a dead sheet); we-world applies the death from that flag, and kills the world body
  of a fighter with FightStatus::Dead by the cause of his `died` row (test `a_choke_death_is_recorded_with_its_cause`).
- GOLDENS, not blessed and not run here. Three separate causes; keep them apart when reading a failure.
  - The snapshot format number moves every fingerprint golden, even when the world is identical: `Engine::fingerprint` hashes the snapshot
    bytes, and these contain `SNAPSHOT_FORMAT` (crates/we-world/src/engine.rs, 6 here: 5 is DECISIONS.md 26 and 6 is DECISIONS.md 27).
    Main's goldens were blessed with 4 (`names_generator`). The bump stays, because an older save must be refused. Expected to fail for this reason alone, as long as the run opened no
    scene of its own (`auto_scenes` is on in the bare and the planet configuration; see the next cause):
    - `golden_matrix` (tests/golden_matrix.rs): all 14 keys of golden/matrix.json, `bare_s3_p40.{genesis,d1,d30,y1}`,
      `planet_s1_p8.{genesis,d1,d30,y1,y1000}` and `planet_s2_p8.{genesis,d1,d30,y1,y1000}`;
    - `full_genesis_builds_a_home_in_a_country_and_is_deterministic` (tests/genesis_full.rs): `genesis` and `after_30h` of
      golden/genesis.json (`year`, `persons`, `seed` and `subdiv` must not move).
    The `genesis` keys cannot have a scene, so for them it is the only reason.
  - The scene changes move the fingerprint of a world that opened a scene, also after that scene closed. `Engine::scene_gaps`
    (crates/we-world/src/scene.rs) puts the gaps the links noted (`Scene.diag`) into `WorldState.gaps`, which is in the snapshot and is never
    cleared. In a bare world every scene notes at least `hazards.no_site` and `hazards.no_weather` (`HazardsLink::scene_start`: no planet
    model, and the constant weather has no hazard hours); in a planet world the fingerprint moves this way only if some link noted a gap. So:
    - `controlled_seed9` of golden/scenes.json (`scene_goldens`, tests/stage_env.rs; a daily scene in a bare world, no fight) moves by the
      format number and by these gaps. `fight_seed5` moves by both too, and by the fight changes below;
    - a key of golden/matrix.json or `after_30h` moves this way if an automatic scene opened in its window or an earlier one of the same world.
    Such a scene opens on the hour grid, when its bodies are behind the clock (`controlled_seed9` opens at genesis, where they are not). They
    are now brought up to the start in the shelter of the daily tick (`step_bodies_to`), not in the environment of the scene as before, so
    the bodies of its cast can differ as well. While a scene is open, its snapshot also has `world_body: true`; a fight in it ran on the new rules.
  - The fight changes move `fight_seed5` further, and possibly `fight_scene_events` (an event count, which the format number cannot move).
    Causes: a person's fear save now rolls on the fight's stream (`cx.key(("fear", moment, actor))`)
    instead of the scene's `("fight", "fear", moment, actor)` key, so its rolls differ; and we-world's sync now also sets
    `FightStatus::Fainted` for a body out from shock. Further causes: scene fighters now notice by the percept rule, and strike awareness reaches the
    scene fear step; `self_wounded` uses the body physics; drownings and mortal wounds kill the scene actor in their own moment; fight rows carry
    their cause. Also: allies who fall outside the fight or after its fear phase count in morale; `Scene.morale.down` and `fell_late` are in the
    snapshot of an open fight; a hold out of reach releases the captive in the world; a current follows `flow_to`, and one of unknown direction (every river
    of a planet sample today) sweeps nobody and gives the gap `fight.water.flow_to`; a won shove in scene water gives into_water / under rows, and
    the footing check only where the head stays out; being swept or shoved into water
    is feared; scene gaps are now in the world ledger and the log. The creature morale rule in KernelPorts is not a cause: both fighters are persons.
    From chunk r1-fight-records: a free strike rolls under its own key; the blows are kept in `WorldState.attacks`, which is in the
    snapshot. The new dice can move `fight_scene_events` too; the ledger and the format number cannot. The new aid rule (a scene bandage or
    tourniquet follows the body's rule, and a failed bandage changes the sheet) is no cause for `fight_seed5` as the test stands: each fighter
    is alone on his side, the controller only strikes, closes in or waits, and the default moves aid only a downed ally. The beast fields and
    the species card are no cause either: both fighters are persons, and the empty fields are not written.
    A key of golden/matrix.json or `after_30h` moves by this chunk's fight changes only if a fight scene opened in its window or an earlier
    one of the same world.
  - Before any bless, separate the causes, with uncommitted changes only:
    1. Put `SNAPSHOT_FORMAT` back at the number the goldens were taken with (4) and run the three golden tests. The `genesis` keys
       must match, and so must every matrix.json and genesis.json key of a world that opened no scene up to that point (no
       `WorldEvent::SceneOpened` in its log). `controlled_seed9` still differs here, and that is expected.
    2. Also make `Engine::scene_gaps` report nothing (one place; it is called at the scene start, after every moment and at the close). Now
       `controlled_seed9` must match. A key with automatic scenes should match unless one of them opened with bodies behind the clock, is
       still open, or was a fight: check these three for it.
    3. For `fight_seed5` and `fight_scene_events`, separate this chunk from r1-fight-ports. Take a scratch tree of r1-fight-ports (2e2d721)
       with main merged in, make changes 1 and 2 there too, and note its two values. Here, on top of 1 and 2, undo this chunk's causes one at a
       time: let `Engine::keep_attacks` (crates/we-world/src/scene.rs) take the records and drop them (an empty ledger is not written), which
       must leave `fight_scene_events` as it is; then use the tag `strike` for a free strike too (`we_fight::strike::strike`). With both undone,
       the two values must be those of the scratch tree. What still differs comes from this chunk and is not explained yet.
    A key that still differs without such a reason has another cause: find it, do not bless it as the format number or the gaps. Only then undo all
    these changes and re-derive the goldens in the reviewed bless step, with a reason per key.
  - Main is merged in (f11c297), so `names_generator` (format 4) is in both sides of the comparison and is not a cause.
  - The asserts before the golden compare (`retreat`, wounds on both sides, end
    `side_stopped`) may also fail, because they depend on who gets frightened. They must not be weakened: if one fails, find the cause,
    and change the seed or scenario only as a reviewed change.
- OPEN: a water zone on the arena of a land place is not in the environment `body_tick` gives the world body, so a person shoved into it is not in
  water for his body and the sync clears his Under. It needs a water environment per position for the body step.
- OPEN: `open_fight` gives a scene fight no fight places (`arena.places` is empty), so edge falls, exits, gaps and drags to a place do not occur
  in world scenes yet.
- RESOLVED in chunk r1-fight-records: items 2 and 8 (status below).
- OPEN: the item 15 heat model (`heat_state` in we-checks).
- OPEN: no production caller sets `FightEnv.blow_db` / `ambient_db`, so the loud-blow branch runs only in tests and in fights built outside a scene.
- OPEN: in world scenes the world body's ColdShock, HandsNumb and ReleasedGrip events reach only `WorldEvent::BodyEvent`, not the fight (no lost
  reaction, no released grip), and beasts have no heat or cold model there (DECISIONS.md 26).

## Integration v3 round 1 status (2026-12-21, chunk r1-fight-records)

- RESOLVED: item 2 (REQ-FIGHT-2). `CombatantInfo.hungry` and `CombatantInfo.eats: BTreeSet<DietItem>` (we-contracts
  fight.rs, `DietItem::{Sapient, Species}`). `strike::wants_to_attack`, `predicates::hunting` (options and the resolver's
  beast-attack dispatch) read them. `FightCtx.beasts`, `BeastDrive` and `Prey` are gone. we-links fills them in
  `open_fight` and refreshes them in `refresh_bodies` (a beast fed since is sated). Behaviour change: only a hungry beast
  closes in with `beast_attack`; before, every scene beast did (every scene beast had a drive entry). Tests
  `beast_hunger_and_diet_come_from_the_fighter_info`, we-links `fight_info_carries_the_beast_drive`.
  `eats` also has the fauna species of the beast's ecology row (`BeastInfo.prey`), not only persons.
  `CombatantInfo.species_card: Option<SpeciesCard{run, swim}>` is filled from the fauna species
  (`we_links::creatures::species_card`, DECISIONS.md 27) and read by `KernelPorts::species_can`. Tests
  `the_species_card_refuses_moves_the_body_cannot_do`, we-links `a_beast_brings_its_prey_and_species_card_into_the_fight`.
- RESOLVED: item 8 (REQ-FIGHT-8). `WeaponRecord.skill`, `contact_cm2` and `range_m: Option<f64>` (`is_ranged()`).
  `kernel::record_of` fills them from the we-checks catalogue row. `FightCtx.ranged`, `RangedSpec` and
  `KernelPorts::ranged_specs` are gone; the strike event's `ranged.max_range_m` is the record's `reach_m`. Test
  `kernel_weapon_record_carries_the_catalogue_row`.
- RESOLVED (we-checks round 4 item 4, REQ-CHECKS-4-LEDGER): `KernelPorts::strike_wound` uses `Judge::attack_logged`
  into `KernelPorts.attacks` (a RefCell: ports answer through `&self`) and `resolve_damage_by_id`. `take_attacks`
  hands the records over. Test `kernel_strike_logs_every_attack`.
- FIXED (found by the ledger): a free strike used the key `("strike", m, att, def)` of the attacker's own strike at the
  same foe in the same moment, so both blows rolled the same dice (one exchange, two blows). A free strike is now
  keyed `("free_strike", m, att, def)`. Test `free_strike_is_its_own_exchange`.
- CHANGED (we-body item 10): `rescue::aid` sends `Effect::Aid` only for the wounds the port's sheet changed, not for
  every bleeding wound, and with the degree the port rolled (`AidResult.degree`). A failed aid's sheet is taken too.
  Test `the_degree_of_an_aid_reaches_the_effect_and_the_sheet`. A dead patient gets no aid (`the_dead_get_no_aid`).
- CHANGED, OWNER TO CONFIRM: an aid that treated a wound uses a consumed item up, after a failed check too; an aid that
  treated none keeps it. Before, a failed bandage slowed the bleeding and stayed in the hand, so it could be tried again
  every moment. The rule came from the workflow task of this chunk, not from an owner decision (DECISIONS.md 27, s10 5.10).
  In a scene, we-links `run_moment` now removes what the fight used up; before, `sync_gear` brought it back every moment,
  after a done aid too. The world gets it back broken at the close: `sync_gear` takes a broken bandage or tourniquet as a
  plain thing, and `Engine::load_gear` does not bring a used item back with an owner who re-enters the scene. Tests
  `a_failed_bandage_that_slowed_a_wound_changes_the_sheet_and_is_used_up`, we-links
  `a_fight_bandage_sends_the_aid_of_the_treated_wound_only`, `a_used_bandage_or_tourniquet_treats_nothing_in_a_later_scene`,
  we-world `an_item_used_up_in_the_scene_does_not_come_back_with_its_owner`.
- DEVIATION, OWNER TO CONFIRM: a fight aid takes one moment. The wound is not pressed first for the 60 s / 30 s of s06 3.13, and the
  helper's hands are not busy for that time (DECISIONS.md 27; open rest in requests/we-body.md item 10).
- FIXED: a moment that fails after its fight keeps the attack records of its blows (`Engine::keep_attacks` also runs at the scene close). Test
  we-world `a_moment_that_fails_after_its_fight_keeps_the_records_of_its_blows`.
- CHANGED: `SNAPSHOT_FORMAT` 6 (crates/we-world/src/engine.rs, DECISIONS.md 27). Saves of formats 3, 4 and 5 are refused as a version mismatch (test
  `a_snapshot_from_before_the_body_state_is_a_version_mismatch`). Whoever merges second takes the next number.
- GOLDENS, not blessed and not run here. By the format number every fingerprint key moves: `genesis` and `after_30h` of golden/genesis.json, all 14 keys of
  golden/matrix.json, `controlled_seed9` and `fight_seed5` of golden/scenes.json. `fight_seed5` also moves by the ledger in the state and by the
  `free_strike` key, `fight_scene_events` possibly by the new dice. The causes and the way to separate them are in the r1-fight-ports
  status above (GOLDENS, steps 1-3). Wounds from a fight now have the fight's derived id in the world's body instead of 1, 2, ...
  (`WoundSpec.id`), and the daily infection dice are keyed by the wound id, so every fingerprint of a run with fight wounds can move.
- FIXED: the default helper chose a tourniquet for a chest wound, or an aid for a limb already under a tourniquet, and was refused every moment.
  He now asks `rescue::aid_target`, the rule of the aid port. Tests `the_default_helper_chooses_no_aid_without_a_wound_to_treat`, we-links
  `a_default_helper_chooses_only_an_aid_that_has_a_wound_to_treat`.
- OPEN (older than this chunk): `sync_gear` ignores the state of weapons and shields, so a broken one still fights.
- FIXED: a catalogue weapon without a valid key was given the fist's key, and a beast's natural weapon without a record was
  skipped. Both are gaps now. Tests `a_catalogue_weapon_without_a_valid_key_is_a_gap_and_no_fist`,
  `a_natural_weapon_without_a_record_is_a_gap_and_not_skipped`.
