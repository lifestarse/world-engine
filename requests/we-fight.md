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
- New fight code `choked` (70 codes now). Body events now carry a `cause` (`asphyxia`, `heatstroke` or `hypothermia`, named as in `we_body::DeathCause`), which the `fainted` and `died` events pass on in `data.cause`. A `died` event whose body event has no cause carries none.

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

Merged into main in aa372aa (2026-12-25): items 4, 5, 6, 12, 13, 15 (markers and death; its heat model stays OPEN below) and finding SPEC5-03 are RESOLVED, item 7 is decided (DECISIONS.md 37); `wecargo test --workspace --no-fail-fast` on the merged tree: 3276 passed, 0 failed, 3 ignored.

One FightPorts change in we-contracts, implemented in we-fight (kernel, stub, resolver) and we-links in the same commit. See DECISIONS.md 37-38.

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
- DECIDED: item 7. No op list on FightEvent; `MomentResult.ops` stays (DECISIONS.md 37).
- RESOLVED: items 12, 13 and 15 (markers and death). `ActorSheet.body: BodyState{core_c, shiver_reserve, immersed_s, breath_held_s,
  hands_numb_at_s, aspirated, choke_out_s, sank_unconscious}` replaces the memo conditions; `PlaceEnv.airway` replaces the `head_under` / `airway_shut` markers;
  the `dead` condition is gone (FightStatus::Dead only). we-links `run_moment` marks the scene actor dead (`alive = false`)
  for any fight death (`predicates::alive`: Dead, Drowned or a dead sheet); we-world applies the death from that flag, and kills the world body
  of a fighter with FightStatus::Dead by the cause of his `died` row (test `a_choke_death_is_recorded_with_its_cause`).
- RESOLVED: goldens re-derived, with a reason per key in BLESS_LOG.md. The causes were isolated by running, not only read:
  - `SNAPSHOT_FORMAT` 7 -> 8 is the only cause for all 18 keys of golden/matrix.json, `genesis` and `after_30h` of golden/genesis.json and
    `controlled_seed9` of golden/scenes.json: with only the constant put back to 7 they have main's values. The fingerprint hashes the snapshot
    bytes, which contain the number; the bump stays, because an older save must be refused (DECISIONS.md 38).
  - `fight_seed12` and `fight_scene_events` (106 -> 171) also move by the bruise rule (a closed bruise of lethality 0 frightens nobody,
    DECISIONS.md 38) and by the new scenario of `scene_goldens` (the controller steps back once after his first wound, limit 120 moments, not 40).
    Main with only these three changes gives this branch's snapshot field by field, so the morale stream, the notice rule, the body state and
    the other changes of this chunk do not move this fight: it does not exercise them.
  - The seed (12) and every assert of `scene_goldens` before the golden compare are the same as on main. They must not be weakened: if one fails,
    find the cause.
- OPEN: a water zone on the arena of a land place is not in the environment `body_tick` gives the world body, so a person shoved into it is not in
  water for his body and the sync clears his Under. It needs a water environment per position for the body step.
- OPEN: `open_fight` gives a scene fight no fight places (`arena.places` is empty), so edge falls, exits, gaps and drags to a place do not occur
  in world scenes yet.
- RESOLVED in chunk r1-fight-records: items 2 and 8 (status below).
- OPEN: the item 15 heat model (`heat_state` in we-checks).
- OPEN: no production caller sets `FightEnv.blow_db` / `ambient_db`, so the loud-blow branch runs only in tests and in fights built outside a scene.
- OPEN: in world scenes the world body's ColdShock, HandsNumb and ReleasedGrip events reach only `WorldEvent::BodyEvent`, not the fight (no lost
  reaction, no released grip), and beasts have no heat or cold model there (DECISIONS.md 38).

## Integration v3 round 1 status (2026-12-21, chunk r1-fight-records)

Merged into main in 2220bec (2026-12-25): items 2 (REQ-FIGHT-2) and 8 (REQ-FIGHT-8), with we-body 10 and we-checks round 4 item 4, are RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3493 passed, 0 failed, 3 ignored, goldens included.
What is marked OPEN below stays open.

- RESOLVED: item 2 (REQ-FIGHT-2). `CombatantInfo.hungry` and `CombatantInfo.eats: BTreeSet<DietItem>` (we-contracts
  fight.rs, `DietItem::{Sapient, Species}`). `strike::wants_to_attack` reads them, and the options
  and the resolver's beast-attack dispatch ask it per target. `FightCtx.beasts`, `BeastDrive` and `Prey` are gone. we-links fills them in
  `open_fight` and refreshes them in `refresh_bodies` (a beast fed since is sated). Behaviour change: a beast closes in
  with `beast_attack` only on prey it wants (hungry, in the diet, noticed), and the default controller lets no beast
  approach; before, every scene beast did (every scene beast had a drive entry). Tests
  `beast_hunger_and_diet_come_from_the_fighter_info`, `options::tests::a_hungry_beast_strikes_beyond_reach_only_at_its_prey`,
  we-links `fight_info_carries_the_beast_drive`.
  `eats` also has the fauna species of the beast's ecology row (`BeastInfo.prey`), not only persons.
  `CombatantInfo.species_card: Option<SpeciesCard{run, swim}>` is filled from the fauna species
  (`we_links::creatures::species_card`, DECISIONS.md 42) and read by `KernelPorts::species_can`. Tests
  `the_species_card_refuses_moves_the_body_cannot_do`, we-links `a_beast_brings_its_prey_and_species_card_into_the_fight`.
  The contract, the resolver and the we-links filling are done; no fight of the running world has a beast yet, see the next entry.
- OPEN, owner we-world (follows from item 2; entry in requests/we-world.md): the running world admits no beast to a scene, so
  `hungry`, `eats` and `species_card` hold a value only in tests. w3 3.4 wants the living creatures of the site inside the arena
  admitted in FIGHT_KINDS. `Engine::open_scene` casts persons only and `Engine::admit` takes a `PersonId`;
  `we_links::creatures::individual` has no production caller; nothing in production puts a creature into `WorldState.creatures`,
  and its `Creature` record has no position.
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
- FIXED: `KernelPorts::aid` rolled surgery without a tool. Surgery needs one (we-checks skills table), so every aid of the bare
  kernel port was `Impossible`. It now has the improvised tool of the body's rule; its quality is one constant for
  we-body and we-fight, `we_checks::resolve::IMPROVISED_QUALITY`. Test `the_kernel_aid_gives_the_degree_it_rolled`.
- FIXED: `KernelPorts::aid` had a rule of its own (every wound times 0.3 on a success, nothing on a failure, a tourniquet on the chest too)
  while it returned the rolled degree. It now has the body's rule on sheets, moved here from we-links `aid_by_body_rule` (deleted), with the
  factor from `we_checks::combat::bandage_bleed_factor`; `ScenePorts::aid` delegates to it. Test `the_kernel_aid_is_the_aid_rule_of_the_body`.
- FIXED: a wound whose id the sheet already holds (a scene key used twice repeats the wound ids) was dropped, and the striker's still told.
  It is not added and is the gap `fight.wound_id` now (DECISIONS.md 42). Test `a_wound_under_an_id_the_sheet_already_holds_is_a_gap`.
- CHANGED, OWNER TO CONFIRM: an aid that treated a wound uses a consumed item up, after a failed check too; an aid that
  treated none keeps it. Before, a failed bandage slowed the bleeding and stayed in the hand, so it could be tried again
  every moment. The rule came from the workflow task of this chunk, not from an owner decision (DECISIONS.md 42, s10 5.10).
  In a scene, we-links `run_moment` now removes what the fight used up; before, `sync_gear` brought it back every moment,
  after a done aid too. The world gets it back broken at the close: `sync_gear` takes a broken bandage or tourniquet as a
  plain thing, and `Engine::load_gear` does not bring a used item back with an owner who re-enters the scene or enters another one while it is
  open. An act that moves the record of a used thing meanwhile does not bring it back either (`Engine::refresh_gear`). Tests
  `a_failed_bandage_that_slowed_a_wound_changes_the_sheet_and_is_used_up`, we-links
  `a_fight_bandage_sends_the_aid_of_the_treated_wound_only`, `a_used_bandage_or_tourniquet_treats_nothing_in_a_later_scene`,
  we-world `an_item_used_up_in_the_scene_does_not_come_back_with_its_owner`,
  `a_thing_used_up_in_the_scene_does_not_come_back_with_its_record`.
- DEVIATION, OWNER TO CONFIRM: a fight aid takes one moment. The wound is not pressed first for the 60 s / 30 s of s06 3.13, and the
  helper's hands are not busy for that time (DECISIONS.md 42; open rest in requests/we-body.md item 10).
- OPEN: no gear row, stock or craft gives a person a `bandage` or `tourniquet` item, so in the running world `rescue::aid` answers `no_item`
  unless the item is supplied from outside; the aid path of a fight runs only in tests until then (details and the test wanted: requests/we-body.md item 10).
- FIXED: a moment that fails after its fight keeps the attack records of its blows (`Engine::keep_attacks` also runs at the scene close). Test
  we-world `a_moment_that_fails_after_its_fight_keeps_the_records_of_its_blows`.
- CHANGED: `SNAPSHOT_FORMAT` 11 (crates/we-world/src/engine.rs, DECISIONS.md 42). Saves of format 10 and older are refused as a version mismatch (test
  `a_snapshot_from_before_the_attack_ledger_is_a_version_mismatch`).
- RESOLVED: goldens re-derived, 23 keys, with a reason per key in BLESS_LOG.md. The causes were isolated by running d33b4b3 with temporary switches:
  - `SNAPSHOT_FORMAT` 10 -> 11 is the only cause for all 18 keys of golden/matrix.json, `genesis` and `after_30h` of golden/genesis.json and
    `controlled_seed9` of golden/scenes.json: with only the constant put back to 10 they have main's values.
  - `fight_scene_events` (171 -> 170) moves only by the `free_strike` dice key.
  - `fight_seed12` moves by the format number, the `free_strike` key, the records kept in `WorldState.attacks` and the wound ids of the fight
    (`WoundSpec.id`). With all four undone it has main's value; with fewer undone it did not in any combination that was run. With the free strike
    under the key `strike` again, the ports' ledger was emptied before every blow, because it refuses two different records under one id.
- FIXED: the default helper chose a tourniquet for a chest wound, or an aid for a limb already under a tourniquet, and was refused every moment.
  He now asks `rescue::aid_target`, the rule of the aid port. Tests `the_default_helper_chooses_no_aid_without_a_wound_to_treat`, we-links
  `a_default_helper_chooses_only_an_aid_that_has_a_wound_to_treat`.
- OPEN (older than this chunk): `sync_gear` ignores the state of weapons and shields, so a broken one still fights.
- FIXED: a catalogue weapon without a valid key was given the fist's key, and a beast's natural weapon without a record was
  skipped. Both are gaps now. Tests `a_catalogue_weapon_without_a_valid_key_is_a_gap_and_no_fist`,
  `a_natural_weapon_without_a_record_is_a_gap_and_not_skipped`.


## r1-body-wiring status (2026-12-25)

Merged into main in 8161df5 (2026-12-26). The test result is in requests/we-body.md, same chunk.

- FIXED: a tourniquet ties the one limb that bleeds most (`rescue::aid_target`, s06 3.13) and leaves
  the other wounds as they are; without an untied bleeding limb it is refused with `aid.no_wound`. Its `Effect::Aid` rows
  name only the bleeding wounds of that limb, and the default controller picks it only where a limb bleeds (tests
  `kernel::tests::a_tourniquet_ties_only_the_limb_that_bleeds_most`, `kernel::tests::a_tourniquet_needs_a_limb_that_bleeds`,
  `tests::a_tourniquet_reports_only_the_wounds_of_the_tied_limb`, `tests::a_helper_ties_only_a_limb_that_bleeds`).
- RESOLVED by main: a tourniquet is no check and cannot fail once it finds a bleeding limb, so the world body and the
  sheet of the fight agree.
