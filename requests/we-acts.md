# Requests from we-acts

Nothing here is blocking: the crate builds and its tests pass against we-core, we-contracts and we-checks as they
are. Each item is worked around locally; the workaround is named so it can be removed when the change lands.

## 1. we-contracts: fields the act pipeline needs on the facts records (s11 2.5)

| Record | Missing | Local workaround |
|---|---|---|
| `BodyCaps` | `manual: f64` (manual-work time multiplier; multiplies door primitives) | `we_acts::Facts.manual` |
| `ActFacts` | `consent: BTreeSet<ActorId>` (who asked for or permitted the act; social qualification) | `we_acts::Facts.consent` |
| `EntityFacts` | `item_kind: Option<ItemKind>` (offer keys `kind:<k>`) | `we_acts::Facts.item_kinds` |
| `BodyCaps` | grasp slots (s11 8.4: left hand, right hand, mouth) instead of the `free_hands` count | `we_acts::Facts.slots: Option<GraspSlots>` (`GraspSlot { kind: LeftHand/RightHand/Mouth, use: Free/Holds(id)/Busy/Lost }`); when None, derived from `free_hands` and `mouth_free` |
| `BodyCaps` | walking speed, m/s (s11 8.10 walking MET by speed) | `we_acts::Facts.speed_m_s` |
| `ActFrame.unbound` | per-role unresolved names (PY-BUG-10) | entries written `"<role>:<name>"` are read per role; bare names count for every role |

RESOLVED (integration v3 round 1, chunk r1-act-facts-fields): all six rows are in `we_contracts::acts` and the workarounds are gone.
`we_acts::Facts` is a plain alias of `ActFacts`, and `ActFrame.unbound` is `Vec<Unbound>`. we-world leaves `consent` empty,
because the world keeps no record of who permitted an act. Details in the status section at the end.

## 2. we-contracts: effect variants with no counterpart yet (s11 8.1)

`we_acts::ActEffect` is the full typed effect list of the pipeline. `we_acts::lower` turns it into
`we_contracts::Effect` where a variant exists. These have none, so they stay typed-only until the contract
grows them (we-sim's `apply_effects` would route them):

* **Entity state by key**: `Effect::ItemState` takes the closed `ItemState` scale (whole, broken, wet, loaded,
  lit). The transformation rules produce open `StateKey`s (cut, cooked, hot, shaped, coated, worn, treated, half,
  spoiled...). Wanted: `Effect::EntityState { entity: EntityId, from: Option<StateKey>, to: StateKey }`. Today
  only broken / wet / lit / whole are lowered for items; place and door states are lowered fully.
  RESOLVED (integration v3 round 1): `lower` sends every open key of a non-place entity to `Effect::EntityState`. we-sim keeps
  it in `WorldState.entity_states`, except the four keys of an item that say how it is joined, not what condition it is in
  (`join_of` in we-sim effects.rs): `worn` and `off` move the item into and out of `PersonSlot::Worn`, `attached` and `detached`
  set and clear `WorldState::attached` (saved; also cleared when a broken thing is mended). Those four are never in
  `entity_states`: read them from the slot and from `attached`, and write them only through the effect. They hold next to the
  condition (a worn cloak can be wet). The prop row `state:attached` (props.tsv, not in the s11 3.8 table; DECISIONS.md 28) makes `detach` possible.
  Tests: we-sim `worn_is_the_slot_of_the_item`, `an_attached_thing_stays_attached_until_it_is_detached`; we-acts
  `an_attached_thing_can_be_detached`; we-world `worn_is_the_slot_the_thing_is_in`, `an_attached_rope_can_be_detached`.
  The menu (`we_acts::offer`) takes every state that holds, not only `EntityFacts.state`: the record's own state behind an open one
  and the joins are known by their props (test: we-acts `offer::tests::an_open_state_keeps_the_offers_of_the_records_own_state`).
  OPEN: no crate calls `we_acts::offer` outside the we-acts tests, so these rows do not reach a running world yet; see
  requests/we-world.md, 'Integration v3 round 1'.
  The keys of a closed scale go to the record of their own entity: item keys to `ItemState`,
  door keys (open, closed, locked) to `Door`; place keys stay `PlaceState`. Tests in we-acts: `state_changes_lower_in_batch_order`
  (items only: the order of several changes), `closed_states_never_reach_the_open_state_store` (every closed key of items and
  doors), `states_of_doors_and_places_lower_to_their_stores`. The state of an actor ("groomed"): we-world
  `the_state_of_a_person_and_of_a_place_is_read_by_the_next_act`. Closed keys are every key of `ItemState` (loaded too) and of
  `DoorState` (locked too). Open keys of items, persons and places are stored and read back by we-world `open_state`; those of doors,
  zones, exits and parts are stored, but nothing reads them yet.
* **Need served**: `ActEffect::Need { who, need: food|relief|breath|rest|sleep, seconds, source }`. `Effect::Need`
  wants a numeric delta the pipeline does not know (the food value belongs to we-body). Wanted: a variant that
  names the need, the duration and the source entity, or we-body consumes `ActEffect::Need` directly.
  OPEN: the sleep of a long act is not credited to the body, because its time is over when the act ends (gap
  `world.acts.effect`, `<verb>:need:sleep: the time of the long act is over`).
* **Learn / Found**: `ActEffect::Learn { who, about: Entity | Topic }` and `Found`; `Effect::Learn` wants a
  ready `FactRef`.
* **Obligation**: `ActEffect::Obligation { from, to, topic }`; `ObligationOp::Create` wants an id and an amount.
* **Owner change**: lowered to `ItemMoved` into the recipient's hand; ownership itself has no effect variant.
  RESOLVED (integration v3 round 1): `ActEffect::OwnerChange` of an item to an actor lowers to `Effect::ItemOwner` only, and we-sim
  writes the item record's `owner`. The hand-over is its own `ActEffect::MoveEntity` (`ItemMoved`): someone else's thing that is
  handed on keeps its owner (test `a_thing_handed_over_changes_owner_only_when_it_was_the_actors_to_give`).
  The owner change is made for a thing that is the actor's or nobody's, and always by `exchange`; the give, lend and return classes
  drop it in the family hook (`ClassMeta.keep_owner`). `things_exchange.buy` turns both the hand-over and the owner change to the
  actor in its family hook (`ClassMeta.to_actor`, s13 6.3.3).
* **Signals other than gestures** (say, show, sound, express, command, permit, declare, rite, touch): the contract
  `Signature` carries only a `GestureKind`.
* **Things made**: lowered to `ItemMade` only when the mass of the inputs is known (`ThingSpec.mass_kg` must be
  positive); the product kind is a `SpecKey` (mixture, thing, produce, text). The `ItemMade` rows come last, because they use up their inputs.
* **Wound side**: a hand wound is lowered to the arm of the hand holding something (else the first usable hand,
  right first) when `BodyCaps.slots` is given. Derived slots name the things held in id order, so the arm
  follows from them in the same way (`ActFacts::working_arm`). Handedness itself is not in the facts. Whose body the wound is
  on: see spec-acts:ACTS-2 at the end of this file.

## 3. we-core: `Degree::Impossible` (-4) versus s11 PY-BUG-8

s11 treats -4 as a major mishap (moderate wound) and says impossibility is a ruling, never a degree. we-core
names the value `Impossible` and we-checks returns it when a check cannot be attempted. we-acts therefore asks
`CheckResult::possible()` first (impossible -> a refusal: body.down, body.tired, species.cannot or thing.no_tool)
and treats a rolled -4 as the major mishap. If a dice outcome can never be -4 in we-checks, the "moderate wound"
branch is reachable only through a family or a forced outcome; a `Degree::Disaster` rolled value, or a note in
we-core that -4 is never rolled, would settle it.

## 4. Integration notes for we-sim / we-world / the family crates

* `WorldState.acts` is `we_acts::ActsStore` (serde; `met` is written as pairs because `ActorId` is not a string key).
* Catalogue: `Families::register(&dyn ActFamily)` then `Families::catalog()`; or `ActsCatalog::load(&CoreData::embedded(), &[FamilyData])`.
* One attempt: `ActsStore::attempt(&AttemptCtx, &mut IdAlloc, actor, &Facts, &ActFrame) -> AttemptReport`
  (`report.contract` goes to `apply_effects` without its `Effect::Trace` rows, whose traces the store has laid; `report.effects` to the owners of the typed-only variants,
  `report.events` to the record through `ActEvent::envelope`, `report.noticed` to perception).
  [28 Dec 2026, fix/r11-links, DECISIONS 91; not built yet: in the world too what an actor notices reaches his knowledge, and the menu, the free acts and the
  acts of a scene take one common path.]
* Scenes: pass `AttemptCtx.step_s = Some(step)`; long or durative acts become processes; call
  `advance_processes` once per moment and `sweep_processes` after routing the reports. The contract of a `ProcessReport` was planned
  when the act started: pass it through `we_sim::effects::settle_late` first and record what that leaves out as gaps.
* Rolls: `SheetRoller { judge, dice: DiceSource::new(seed, DiceScope::Act), sheets }`; key
  `("acts", family, actor, skill, n)`.
* `KIND_AUDIENCES` (13 kinds, prefix `acts.`) and `DOMAINS` (empty) are exported for the workspace checks.
* Time use (s11 8.9): `we_acts::time_use(&cat, &store.log)` sums logged seconds per ATUS code and major category;
  run it before `drain_log` or on the drained entries.
* Effect routing: `report.contract` goes by `Effect::owner`. The typed-only variants of `report.effects` have no owner method:
  we-world matches on them in `Engine::route_typed` (dispatch/residue.rs), and one it cannot route is the gap `world.acts.effect`.
  Those of a long act come with its `ProcessReport` and go the same way when it ends (`Engine::settle_long_act`, `route_late`).
* BLS check (s11 8.9): `compare_bls(&time_use(..), actor_days)` against the embedded `BLS_2023` table (checked against the ATUS 2023 release, Table 1, in pass 4).
* Verb coverage: `we_acts::verb_coverage(cat, pred_prims, verbnet_json, Some(atus), Some(compendium))` adds the
  gerund/verb -> VerbNet member -> predicate -> primitive matching of the Python acts_coverage (ATUS, Compendium,
  VerbNet class status). O*NET DWA and the met_keys check need the trades family data and stay with that crate.
* Coverage (s11 3.14, invariant 6): `we_acts::coverage::report(cat, pred_prims_text, Some(verbnet_json),
  Some(atus_tsv))` is for a build tool (a future `tools/acts-coverage` binary can call it); nothing in the
  engine reads the corpora. The crate test runs it on the Python corpora when they are on disk.
* The facts must contain the actor's own place and any place or actor used as a role filler (frame validation
  refuses unperceived ids), and the actor itself when it is the patient (groom, treat oneself).

## Integration round 1 status (2026-12-20)

- OPEN: nothing in this file was implemented upstream in this round; every local workaround named above is still in place and still needed.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 3 - we-checks now documents and tests that `degree_of` never returns `Degree::Impossible` for a real roll (1..=100, any target 1..=99), and we-core documents that `Degree`'s Ord follows `value()` (test `degree_order_is_value_order`). -4 stays "not attempted".
- PARTLY: item 2 - the Close / Trust tie scales and the Wounded / Abducted / Robbed / Disobeyed offence kinds now exist in we-contracts; the other effect variants are still missing.
- OPEN: item 1 (facts fields) and item 4 notes (Facts builder from the world).

## Integration round 3 status (2026-12-20)

- No item of this file was resolved in round 3; the OPEN items of round 2 stand.


## Integration v2

we-acts now provides (additive API only; no existing signature changed, the save of a world with no stateful family is byte-identical because the new field is skipped when empty):

* `ActFamily::state() -> Option<SimpleValue>`, `ActFamily::load_state(&SimpleValue)`, `ActFamily::daily(&DailyCtx)` (all default no-ops) and `ActsStore.family_state: BTreeMap<FamilyId, SimpleValue>` (serde default, skipped when empty). `ActsStore::attempt`, `advance_processes_with` (re-check) and the new `ActsStore::daily(&Families, &DailyCtx)` / `ActsStore::price_in` load the stored state into the family before its hooks and take it back after. So a family state lives in `WorldState.acts` and its snapshot even when the world rebuilds `FamilyRegistry::standard()` per act.
* `DailyCtx { day, now, world: &dyn DailyWorld }`, `DailyWorld::weather(&TargetRef, day) -> Option<DayWeatherView { t_c, rain_mm, density }>`.
* `ActsStore::close_day(&ActsCatalog, day) -> DayActs { day, time_use, rows }`: takes every log row except those of processes still going, and sums them with `time_use`. It is the day-boundary drain; `drain_log` still takes everything.

Requests (REQ-ACTS-MAT-3, REQ-ACTS-WIRE-3):

1. we-acts-material: implement `state` / `load_state` / `daily` on `MaterialFamily` for LAND_ANIMALS. `state` serializes the `LandStore` and returns `SimpleValue::NULL` when it equals `LandStore::default()`, so no golden changes until land is used. `load_state(NULL)` resets to the default. `daily` calls `daily_to(ctx.day, weather adapter over ctx.world, now_h from ctx.now)`. Callers of `set_land_store` / `land_store` must then go through `ActsStore.family_state`.
   - RESOLVED (merge 23694bf, chunk r1-family-state-world).
2. we-world, two parts:
   - RESOLVED (chunk r1-family-state-world): `Engine::acts_day` calls `ActsStore::daily` with a weather adapter at each standard day boundary, and once at the end of `Engine::long_skip` for the last midnight it passed. Tests: we-world `a_plowed_field_is_saved_with_the_world_and_ticks_every_day`, `a_long_skip_ticks_the_land_store_like_the_same_days_in_steps`.
   - RESOLVED: the `close_day` part. `Engine::acts_day` (crates/we-world/src/dispatch.rs), called from `grid_hooks` at each day boundary and once at the end of a long skip, closes the day that ended and logs its time use as `WorldEvent::ActsDay`; only the rows of long acts still going stay in the log (we-acts test `close_day_bounds_the_log_and_keeps_going_processes`; the event is asserted in we-world tests/long_acts.rs).
3. RESOLVED: `ActsStore.made` (MadeRec) is drained by `Engine::settle_made` (crates/we-world/src/dispatch.rs) after every act contract, done at once or late. The item and its id come from the `Effect::ItemMade` of the contract (or from the residue of a staged material family); for an act that is not staged on a material family, a record without its `ItemMade` is the gap `world.acts.made_lost`; for a staged one the residue makes the things and reports those it cannot make (`world.acts.residue`, `world.acts.late`). Of long acts that end in one moment each settles only its own records. Tests: we-world `a_made_record_without_its_item_is_a_gap_and_leaves_the_store`, `long_acts_that_end_together_settle_their_own_made_records`.
4. RESOLVED: one `FamilyRegistry` with its merged catalogue is built per engine (`dispatch::ActsSetup`, held as `Engine.acts`, built at genesis and on open), not per act. Test: we-world `a_free_act_reads_the_family_state_of_the_engine_registry`. The land store is the family state of the world (items 1 and 2).

## Integration v3 round 1 (chunk r1-act-facts-fields)

Merged into main in fb45ab9 (2026-12-25): item 1 (REQ-ACTS-1; `consent` stays empty, see below) and finding spec-acts:ACTS-2 are RESOLVED; `wecargo test --workspace --no-fail-fast` on the merged tree: 3324 passed, 0 failed, 3 ignored.

- RESOLVED: item 1. `BodyCaps` has `manual`, `mouth_free`, `slots: Option<Vec<GraspSlot>>` and `speed_m_s`; `ActFacts` has `consent`; `EntityFacts` has `item_kind`; `ActFrame.unbound` is `Vec<Unbound { role: Option<Role>, name }>` (a name with no role speaks for every role). `GraspSlot`, `SlotKind`, `SlotUse`, `SpeciesCaps::has_hands` and the slot / manual / tempo / speed helpers live in we-contracts; `we_acts::Facts` is `pub type Facts = ActFacts` and `we_acts::human_facts()` replaces `Facts::human()`. we-world `act_facts_without` (through `own_facts`) fills the slots (right hand first, a hand whose thing has no facts is busy; a thing takes max(1, grips) hands, so a two-handed thing is `Holds` in both; a hand whose arm is under a tourniquet or whose limb is lost, `limb_told` 2, is `Lost`), `free_hands` as the count of the Free hand slots, the manual factor (1 / max(caps.fine, manual_floor), s06 3.23; caps.fine already has the hand factor, arousal, alcohol and wounds in it), the walking speed (we-body `speed_ms` with what the person carries, the water soaked into wet things included: `we_space::items::load_kg`; a thing dropped or wrested in an open scene fills no hand and is not carried, `Engine::own_facts`, test `a_two_handed_thing_dropped_in_a_scene_frees_both_hands`), `item_kind` from the item record and per-role unbound names. The mouth slot is always `Free`: the world holds nothing in the mouth.
  - Tests: we-contracts `act_fields_round_trip_and_old_records_read_with_defaults`, `act_fields_are_validated`, `grasp_slots_are_explicit_or_derived`, `unbound_names_speak_for_their_role`; we-acts `judge_unknown_and_unbound`; we-world `held_things_have_the_props_mass_and_kind_of_their_items`, `the_body_fills_the_grasp_slots_manual_factor_and_walking_speed`, `a_two_handed_thing_fills_both_hands`, `a_hand_whose_arm_does_not_work_is_lost`, `water_soaked_into_worn_things_slows_the_walk`, `numb_hands_and_alcohol_slow_manual_work`.
  - OPEN (we-world): `consent` stays empty, because the world records no permission. The core judge asks it before it names an offence (`quals` in judge.rs), so in a world it never finds a consent. RESOLVED (merge 12f998f; effects-contract#19, DECISIONS 68): a thing handed to its owner needs none, it is no theft (`an_owner_who_gets_his_thing_back_is_not_robbed`, we-world `handing_a_thing_to_its_owner_is_no_theft`). OPEN, owner: s13 tags no return at all; here a borrowed thing returned to somebody else than its owner is still tagged as a theft.
- RESOLVED: spec-acts:ACTS-2 (item 2, "Wound side"). The core mishap wound names its victim: `ActEffect::Wound { who, by, .. }`, with `who` the living patient within reach of a cut or burn of a matter primitive (`living_patient` in outcome.rs) and else the actor (DECISIONS 39). The actor feels `hurt` only by a wound of his own, also by one that the family hook adds after the core outcome (RESOLVED, merge 12f998f; act-facts-fields#52, #54: we-acts `a_wound_by_the_family_hook_is_felt_as_hurt`, we-acts-material `generic_cut_through_the_pipeline_names_the_actor`).
  - What reaches the rule in a world: `heat` and `cook` (a burn) and `assemble`, as in `sew` (a cut). The judge refuses `cut`, `ignite` and `dismantle` on a living body, which has none of the props they need (`cuttable`, `flammable`, `assembled`). OPEN, owner: whether an act outside a fight can cut a living body.
  - Outcome and lowering: we-acts `a_fumbled_cut_wounds_the_living_patient_not_the_actor`, `a_slip_does_not_wound_a_patient_out_of_reach`, `the_actor_feels_hurt_only_by_a_wound_of_his_own`.
  - Pipeline (effects, event and contract): we-acts `an_attempt_that_burns_a_living_patient_wounds_the_patient`, `an_attempt_that_sews_a_living_patient_wounds_the_patient`; the refusal `the_judge_refuses_to_cut_a_living_body`.
  - Bodies of a world: we-world `a_mishap_on_a_living_patient_wounds_the_patients_body` (sew and heat, both let through by the judge; it refuses cut).
- `ActFamily::outcome_extra` is told the actor and the act number (`actor: ActorId, n: u64`, requests/we-acts-material.md 8 and 10). `ActEffect::doer`, by which the families guessed the actor, is removed.
- `ActsCatalog::thing_props` takes the tool props from a broken thing (DECISIONS 40).
- A name left unresolved in the frame is never replaced (s11 3.3, PY-BUG-4 and PY-BUG-10): the core judge translates a step role back to its frame role and refuses an unresolved tool as `ThingNotSeen`, the material and the social families refuse an unresolved name of any entity role, and we-world stages no act with one. Tests: we-acts `unbound_name_follows_the_renamed_role_of_fill`, `an_unresolved_tool_is_not_replaced`; we-acts-material `an_unresolved_name_is_not_seen`; we-acts-social `an_unresolved_name_is_not_seen`; we-world `a_vanished_thing_is_not_replaced_by_another`, `a_vanished_opponent_is_not_replaced_by_who_is_around`.

## Integration v3 round 1 (chunk r1-family-state-world)

Merged into main in 23694bf (2026-12-26): items 1 and 2 (REQ-ACTS-MAT-3) and finding spec-acts:ACTS-10 are RESOLVED, spec-acts:ACTS-1 is only PARTLY RESOLVED, its open parts are listed below; `wecargo test --workspace --no-fail-fast` on the merged tree: 3660 passed, 0 failed, 3 ignored, goldens included.

- RESOLVED: items 1 and 2 of the Integration v2 requests (REQ-ACTS-MAT-3). `MaterialFamily` implements `state` / `load_state` / `daily` for LAND_ANIMALS; we-world runs `ActsStore::daily` at the standard day boundary (`acts_day`, next to `close_day`) and keeps the land store only in `ActsStore.family_state`.
- API change: `DailyWorld::weather` now returns `Option<DayWeatherView>` (None = unknown). A fixed `DayWeatherView` could not say "unknown", so a world without the weather of a place would have had to make one up. `land::daily` likewise takes `Option` weather and skips a place whose weather is unknown. Only when there are plots and the weather of no place is known does it leave the store untouched (`Err(place)`); `MaterialFamily::daily_to` stops before such a day and catches up later (DECISIONS 49).
- API change: `ActFamily::judges_alone(plan, facts)` (false by default) and the saved flag `Process.alone` (left out when false). For such a plan the core asks only its gate, `judge_family_plan`, at the start and in every re-check of a long act. The gate also asks for hands that work and, for a step that heats, for a fire (DECISIONS 43; tests `a_family_that_judges_alone_keeps_the_core_gate`, `a_family_that_judges_alone_needs_hands_that_work`, `a_heating_judged_by_its_family_stops_when_the_fire_goes_out`).
- API change: `ActFamily::uses_hands(plan)` (true by default), passed to `judge_family_plan` as its last argument: a class that needs no hands is not refused for the hands of its steps (DECISIONS 43; tests `an_act_that_needs_no_hands_is_not_refused_for_them`, we-acts-material `hurt_hands_refuse_only_the_elements_acts_that_need_hands`).
- API change: `ActFamily::kept_degree(plan, facts)` (None by default): the degree of a work that goes on without a new roll, which the core then reports (DECISIONS 43; we-acts-material test `a_continued_land_work_keeps_its_degree`).
- spec-acts:ACTS-10, RESOLVED (merge 23694bf): the state of a family lives in `ActsStore.family_state` and so in the snapshot; the adapters hold nothing between calls (requests/we-world.md, 'act registry cache').
- spec-acts:ACTS-1, PARTLY: land field work and the elements acts are staged on typed facts. OPEN: the other land classes, the elements acts that hang on a fact the world lacks, and the violence, motion, knowledge, things/exchange and talk families take the generic path with the gap `world.acts.typed` (requests/we-world.md).
- Status of this chunk: the workspace with all its targets builds without warnings at 283626d (the merge of main of 2026-12-25 included). The tests of the changed crates and of their dependents ran there: 2962 passed, 3 failed, and the 3 were the fingerprint goldens. They move only by `SNAPSHOT_FORMAT` 11 -> 12; the 22 keys were re-blessed in c222104 (reasons in BLESS_LOG.md), and the golden tests pass with them. The later fixes are built and tested too: those of 07c8f4e (the works of acts are `LinkWorldData.features`, drying keeps the water left, the gap of every unstaged family is tested) and those of 121f9f4 (the sheet of a shelter stays at its place, an empty pot in the rain is filled with the rain of one step, each long act settles only its own made records). The workspace with all its targets builds without warnings at 978a94a (07c8f4e and a doc wrap) and at 121f9f4. Tests of the crates changed since the run before and of their dependents: we-sim, we-links, we-world and we-cli at 978a94a, 1305 passed, 0 failed; we-world and we-cli at 121f9f4, 712 passed, 0 failed. The goldens of c222104 still match in both runs. These were runs of the changed crates and their dependents, not of the whole workspace. Written by reading after 121f9f4 and not built or run yet: what is worn is no fuel, a kindle or a feed with only the fuel of the place is not staged, and the test that a torch at hand is no fire to heat on (DECISIONS 43).
- Merge of main (2026-12-25): the DECISIONS entries of chunk r1-act-facts-fields are 39 and 40. A saved going act names the doer of a wound and keeps its unresolved names per role, so we-world `SNAPSHOT_FORMAT` is 9 and we-sim `SAVE_FORMAT` is 5. Both numbers are hashed into every fingerprint, so the fingerprint goldens moved; they were re-blessed in 4785058 (reasons in BLESS_LOG.md).
