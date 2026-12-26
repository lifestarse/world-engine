# Requests from we-acts-social (Wave 4, spec s13)

Workarounds are local; nothing upstream was edited.

1. **we-contracts: exact trace keys.** `effect::TraceKind` has 11 coarse kinds. The families produce exact keys
   ("lock_scratches", "rope_bits", "pyre_ash", "scent_transfer" ...). Workaround: `common::Trace.kind` keeps the exact key,
   and `family::trace_kind` maps it to the coarse kind. Request: a `TraceKey` (slug) next to `TraceKind`.
   RESOLVED (merge 3261b2d, integration v3 round 1): `Effect::Trace.key: TraceKey`, kept by both lowerings and shown in `WhereView.traces`.
2. **we-acts: typed family facts on the ActFamily hooks.** The hooks see only the generic `we_acts::Facts`, so the adapters in
   `family.rs` give skill, difficulty, seconds, MET and traces only. The full engines (`violence::run`, `motion::run`,
   `knowledge::run`, `things::run`, `talk::run`, `paf::resolve`) need typed facts. Request: an opaque typed payload on
   `Facts` (or a family-staging API), as we-acts-material also asked.
   Pass 3 workaround: module `staging`. The world stages typed facts with `SocialFamily::stage(Staged::…)`, keyed by
   (actor, class id) in a Mutex<BTreeMap> on the adapter. judge_extra then applies the typed refusal, cost_extra/met_extra
   apply the typed price, and outcome_extra runs the typed engine with the dice fixed to the pipeline's degree. It appends
   the rows that ActEffect can express (Posture, SkillUsed, StateChange, OwnerChange, Learn, traces) and keeps the full
   typed run for `SocialFamily::take_outcome`. The request still stands: a payload on Facts would make the side channel unnecessary.
3. **we-acts: ActEffect variants** for tie deltas, mood, society records, estimates, money and goods (double entry),
   obligations and settlements, and symbolic fx. Workaround (pass 2): `contract::lower_outcome` now lowers the journal to the
   contract `we_contracts::effect::Effect` enum (Time, Wound, Posture, Door, Grab, Tie for Respect/Grudge/Fear, Mood for
   Pleasure/Arousal, Skill, Money, Thing, ItemMoved, Trace with a place, Offence for persons), and `contract::apply_mind`
   applies the mind-owned part through `we_mind::apply_action_effects`. Still kept in `Lowered.kept` because the contract
   has no variant: Close/Trust ties, Stress mood, State, Known, Estimate, Made, Move (needs a Location), Perceive, Rehearse,
   Record, Fx, Request, Need, Obligation (needs an ObligationId allocator), Settle, Owner. Request: either ActEffect variants
   or contract Effect variants for these, plus an ObligationId/ProcessId allocator handed to families.
   Pass 3: `contract::lower_outcome_in(o, &mut LowerCtx{now, at, ids: &mut dyn IdSource})` also lowers these rows: Need (contract NeedKey),
   Known (Effect::Learn), a finished Move to a place, place and item states (PlaceState/ItemState), Made (ItemMade at `at`, or
   Text Write on an existing text), money obligations (ObligationOp::Create with ids from IdSource), a Settle whose open
   obligation IdSource knows (Close), and an unfinished process (ProcessOp::Start). `SeqIds` is a deterministic local
   allocator. Still kept: Close/Trust ties, Stress mood, Estimate, Perceive, Rehearse, Record, Fx, Request, Owner, goods
   obligations, unknown settlements, non-ItemState item states, and unfinished moves.
   PARTLY RESOLVED (merge 3261b2d, integration v3 round 1): Stress mood (`MoodAxis::Stress`), Owner of an item (`Effect::ItemOwner`) and open item
   states (`Effect::EntityState`) are lowered; `SeqIds` / `IdSource` are the we-contracts ones, re-exported. The state flags of an
   actor and the other rows named in the v3 round 1 status below are still kept.
4. **we-contracts: TieScale has only Fear, Respect, Grudge and Debt.** The talk tables also need Close and Trust.
   Workaround: `common::TieAxis` has five axes.
5. **we-contracts: OffenceKind lacks Wounded, Abducted, Robbed and Disobeyed.** Workaround: `common::Offence` has 12 kinds, and
   `Offence::kind()` maps each one to the nearest contract kind.
6. **we-body: locomotion and timing port.** Body timings are reference constants marked [unverified] (Timing defaults,
   things::timing()). These are: take, close door, key in lock, bolt and round. Request: a body port that answers them per body.
7. **we-space: gravity parameter.** `transport::cart_speed_ms` uses a fixed G. Motion takes the planet's g as a fact
   (`MFacts.g`); the request is to add a `g` argument.
8. **Manifest:** we-mind is now used (contract::apply_mind). indexmap and we-society are still unused and cargo warns.
   They were left in place to keep Cargo.lock untouched (it sits outside this crate). The workspace owner can drop them.
9. **we-checks: stable Degree::Impossible semantics.** The play/art/faith grade treats -4 as "not attempted" (s13 8.3.7). Please confirm.

Pass 4: the paf faith, festival, sacred and rite name seeds now become words through we-names: `paf::name_customs(&Customs, &NameService, LanguageId) -> CustomsNames` (NameKind::Faith, raw key `paf:<faith>:<group>:<key>:<seed>`). No upstream change needed for this. Items 1-9 above are otherwise unchanged; the upstream APIs they ask for (ActFamily payload, OffenceKind, TieScale, TraceKey, cart_speed_ms g) were re-checked and are still absent.

Pass 5 (review fixes):
10. **we-body: drag_plan gravity and a light carrier view.** s13 4.3.4 asks motion drag to delegate to body.carry.drag_plan.
    `we_body::locomotion::drag_plan` uses Earth's fixed G and needs a full `MoverView` per carrier. Motion keeps the
    local [NEW] friction model (planet g from `MFacts.g`, a Gap when unset). Request: a `g` argument on drag_plan and
    need_force, then motion can delegate.
11. **we-space break on facts.** violence break_barrier now delegates to `we_space::doors::door_act(Break)` when the
    staged `VDoor.space` carries the contract `Door`. It runs on a throwaway one-door PlaceGraph, and the world applies
    the state change through the Door effect. A pure `door_break(&Door, force) -> DoorOutcome` in we-space would remove
    the throwaway graph.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 8 - the unused `we-society` and `indexmap` dependencies are removed from the manifest.
- OPEN: items 1-7, 9-11 - not implemented; workarounds stay.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 4 - `TieScale::Close` and `TieScale::Trust` exist; `contract::tie_scale` is total and the insult test now expects an `Effect::Tie` with scale Close.
- RESOLVED: item 5 - `OffenceKind` has Wounded, Abducted, Robbed and Disobeyed; `common::Offence::kind` maps one to one; we-sim law and we-links society map them.
- RESOLVED: item 9 - `Degree::Impossible` is never rolled (we-checks test) and Degree order is value order (we-core doc and test).
- OPEN: items 1-3, 6, 7, 8 (partly: we-mind used), 10, 11.

## Integration round 3 status (2026-12-20)

- RESOLVED: item 8 - the manifest lists neither indexmap nor we-society any more.
- NOTE: item 7 - `transport::cart_speed_ms` needs no g: the draw force and the beast's pull both scale with g, so g cancels in the speed and in the overload test.
- OPEN: items 1-3, 6, 10, 11.

## Integration round 5 status (2026-12-21)

- RESOLVED: item 10 - we-body `DragEnv::with_g` and `MoverView::light` exist. Motion drag now calls
  `we_body::locomotion::drag_plan([Carrier{MoverView::light(30, height, mass), max_force_n}], kg, 0, DragEnv::land(ground, tan slope).with_g(g), metres or 1)`.
  An impossible plan refuses with cant_move. Otherwise speed and MET come from the plan: `MCost.met_value` is passed
  through `Staged::met_value` to `met_extra`. An unset g or max_force_n is still a Gap. The local friction model and
  the walk*0.5 cap are removed (tests_spec round5_fixes::drag_*).
- FIXED (s13 4.3.4 wade): the ford speed is now `we_body::locomotion::speed_ms(view, Walk, MoveEnv{depth_m, slope, ground, lux, load})`,
  with the facts' walk speed as an upper bound. The invented [NEW] depth formula is removed.
- FIXED (s13 3.3.4 step 3): a delegated violence verdict carries no quals.
- FIXED (s13 6.3.2 haggle): the automatic deal at the ask is removed, so three refusals now give trade.no_deal. Each round
  passes a Benefit ground of weight 0.3 + 0.2 n through the required port method `Physics::persuade_with`, and
  JudgePhysics forwards the grounds to we_checks `Judge::persuade`. The method had a default body until chunk
  r1-dead-won removed it (it dropped the grounds unseen): every port must now answer the grounds itself.
- NOTE: the light mover view has no age (MActor carries none), so it uses a reference adult of 30. A body port that
  supplies the full MoverView (age, speed caps, effort) would make drag and wade exact for the young, the old and the injured.
- FIXED (chunk r1-dead-won, not built): a haggle, an opposed play/art/faith act and a watched act with a missing sheet
  are a `sheet` gap, not trade.no_deal or a plain check. So are the talk classes (`talk::roll`): a persuade or consent
  class without the recipient's sheet is `Gap("sheet", ["persuasion"])`, not a refusal, and an opposed class without the
  opponent's sheet is `Gap("sheet", ["skill"])`, not a plain check. Only an opposed act with no recipient at all is still
  a plain check. `Physics::stealth_vs_attention` takes the hider's CheckSpec, so
  a watched hide or appropriate keeps the '+1 dark' of s13 6.3.4 and a watched poisoning or ambush its VeryHard.
- FIXED (chunk r1-dead-won, not built), things roles gate (s13 6.3.1): a patient of a kind the class does not take is
  refused with the new reason `frame.wrong_patient` (`things::patient_kind_ok`; tying a person and breaking a door are
  delegated before the gate). Putting in and packing must name a container item or the own bag, else
  `frame.no_destination` or `frame.wrong_destination`. These are frame errors: no attempt and no time.
- FIXED (chunk r1-dead-won, not built), things outcomes: Weigh gives one Estimate row per weighed patient, each with the
  band of its own mass (it was one row, keyed by the first patient, with a joint mass). A Barter whose material is cash
  moves one coin from the other side to the actor (it moved nothing). Unpack also empties the own bag, and what it takes
  out is no longer hidden.
- FIXED (chunk r1-dead-won, not built): knowledge.weigh of a thing with no known mass is `Gap("mass", ["mass_kg"])`, not
  an estimate of 0 kg, and it is not offered.
- FIXED (chunk r1-dead-won, not built): the `Known` keys and values name an entity by the text form of its id
  (`TargetRef::fact_word`); `ent_key` stays for roll keys and state keys. An observation turns an id in a fact key into
  a handle (we-world `handle_key`). An id in a text value does not become a handle: `redact_ids` shows it as "?".
  No social `Known` row reaches the running world yet, see the next item.
- OPEN: the content and source of social `Known` rows. `Engine::social_typed` (we-world dispatch/social.rs) stages only
  play_art_faith, which emits no `Known`; things, talk, knowledge and violence do emit it and are not staged. Whoever
  stages one of them must first fix the path of the row: `family::lower_act` keeps only the key and drops `vals`
  (`hidden_by`, `found`, the content of `said.*`), and `route_typed` (dispatch/residue.rs) then stores the flag true with
  source Seen for every row, so hearsay is remembered as seen. `known_value` and `known_source` have the right answer,
  but only `contract::lower_one_in` uses them and nothing in we-world calls it. Fix: `lower_act` returns None for
  `Known`, and `Engine::apply_soc` lowers the row through `lower_one_in`. That alone is not enough: `lower_one_in` sets
  `KnowSource.from` to None, and the precheck of `we_sim::apply_effects` refuses a Heard fact without a teller
  (`said.*`, `gift.*`) and every Inferred one (`reckon:*`). So the row must also carry its teller, and we-sim needs a
  way to take the bases of an inference.
- FIXED (chunk r1-dead-won, not built): a lost violence force contest records the wrestling degree of the actor himself:
  `Physics::force_vs_force` returns who won and that degree. Breaking a hold stays 2 / -1.
- FIXED (chunk r1-dead-won, not built): the text form of ids also in the `Estimate` keys of weighing (count, length, mass,
  dir) and in `trace:<id>` (`TraceFact.id` is the text of a TraceId or a `fact_word`). A `Known` value that is not a
  finite number keeps its row in `Lowered.kept`; `known_value` used to store it as true or null.
- OPEN: haggle does not stop on cannot_communicate (s13 6.3.2), because the persuade port returns only a bool.
- OPEN: items 1-3, 6, 11.

## Integration v3 round 1 status (branch fix/r1-effects-contract)

- RESOLVED: item 1 - `Effect::Trace` and `ActEffect::Trace` carry `key: TraceKey` next to the coarse kind. `family::lower_trace`
  and `contract::lower_outcome` keep the exact key, and the observation shows it in `WhereView.traces`. A key that is no valid
  `TraceKey` is never coarsened: `lower_outcome` leaves it in `Lowered.kept_traces`, the family hook in the typed outcome, where
  `Engine::settle_social` finds it by the same `lower_trace` and records the gap `world.acts.social` (`<class>:trace:<kind>`). A bad
  key in a class table, the play/art/faith variant lists included, fails the family build (tests `traces_keep_their_exact_key`,
  `a_staged_act_lays_its_exact_trace_keys`, `a_bad_trace_key_of_a_class_or_a_variant_fails_the_build`; we-world
  `a_trace_without_a_valid_key_is_a_gap`, we-acts-social `lower_trace_refuses_a_key_that_is_no_trace_key`). The trace also carries the
  sense of its row in the family trace table (`family::trace_channel`), and the class-table path gives it the lifetime the typed
  engine would (test `generic_traces_keep_the_life_and_sense_of_their_family`).
- PARTLY: item 3 - now lowered by `contract.rs`: Stress mood (`SocEffect::Mood` carries the contract `MoodAxis`,
  re-exported from `common`; we-mind sends it to `mood.stress_add`), Owner of
  an item (`Effect::ItemOwner`, also to nobody) and, in `lower_outcome_in`, open states of items and of other things
  (`Effect::EntityState`; place states stay `PlaceState`, closed item keys `ItemState`, a plain "hidden"
  `ItemHidden`). `IdSource` / `SeqIds` are re-exported from we-contracts. we-sim applies the new effects.
  Still kept in `Lowered.kept` even with a context: Estimate, Perceive, Rehearse, Record, Fx, Request, goods obligations and
  goods settlements, a money settlement whose obligation `IdSource` does not know, states that are cleared or carry values
  (except a plain "hidden"), every state flag of an actor (in_water, swept, riding...: he has several at once, and `EntityState`
  holds one per entity), unfinished moves and moves to anything but a place, unknown need keys, rows whose key is no valid
  contract key, things made with no known place, things made on something (except a text written on an item), and mind rows (tie, mood, skill, need,
  knowledge) of an actor that is not a person.
- NOTE: we-world does not call `lower_outcome` / `lower_outcome_in`. It takes the typed outcome (`take_outcome`) and
  `dispatch/social.rs` routes Mood, Tie, an Owner given up to nobody, a plain "hidden" of an item (set and cleared) and Known
  through `contract::lower_one`; a row it cannot route is the gap `world.acts.social`. A heard fact ("said.p2.oath", "gift.p2")
  names its teller, whom `known_teller` reads from the key; without one the knowledge store refuses it. Inferred facts
  ("reckon:*") carry no bases and are refused too (gap `world.acts.social.apply`).
- NOTE: the audience rows of a play/art/faith act reach who watches it (we-world test `a_full_rite_relieves_its_audience`,
  DECISIONS.md 27).
- NOTE: what produces these rows in a running world. Only play/art/faith is staged, and `paf::resolve` writes its moods as symbolic
  rows (`Fx{what: "mood", key: "p" | "a" | "stress"}`), never as `SocEffect::Mood`. we-world `fx_mood` gives each step its size
  (DECISIONS.md, "One step of a symbolic mood row") and sends it to the mind, so a staged act moves stress (test
  `a_play_art_faith_act_relieves_stress`). The omen of a divination is no mood axis and stays a gap. The talk engine, the only
  one that writes `SocEffect::Mood` itself (pleasure only), is not staged (item 2), and neither are the engines that write actor flags.
- NOTE: `family::lower_act` leaves a State row with values (who stole it, when) in the typed outcome; the world records it as the gap
  `world.acts.social` (`<class>:state`, we-world test `a_social_state_with_values_is_a_gap`). It also leaves there the flags of an
  actor (the same gap, test `flags_of_an_actor_are_gaps`), "hidden" of an item, a fact with values or not seen, and an item put
  in another slot than the hand.
- NOTE: things_exchange give, lend and return keep the owner (`ClassMeta.keep_owner`, s13 6.3.7; we-world test
  `only_a_gift_of_an_own_thing_changes_its_owner`). A lend on the class-table path still records no debt.
  `talk_society.negotiate` has no `exchange` step, so it moves nothing. A class-table `buy` brings the thing to the actor and makes
  it his (`ClassMeta.to_actor`; test `buying_brings_the_thing_and_negotiating_does_not`). It is refused with `thing.none` when the frame names no person as the
  seller (role recipient; a shop included) or when the thing is not owned by a named seller (role patient; tests
  `a_purchase_needs_a_seller_whose_thing_it_is`, we-world `a_purchase_from_nobody_is_refused`). A class-table `sell` of a thing of a
  third person is a `Stole` with him as the victim (s13 6.3.4; `ClassMeta.sells`, tests
  `selling_a_thing_of_somebody_else_is_a_theft_from_the_owner`, we-world `selling_a_thing_of_a_third_person_is_a_theft_from_him`). The stake of a game goes into the
  winner's hand with its ownership, unless it belongs to somebody who does not play (DECISIONS.md 27; test `the_stake_of_a_game_goes_to_the_winner`).
- OPEN: until the things family is staged, a class-table `buy` or `sell` moves no money, and `barter` does not hand over the
  `material`. A purchase from a shop is refused instead of delegated to the shop `buy` (s13 6), and the seller must own the thing,
  because the generic facts do not tell who holds it (s13 6.3.1 `seller_has`).
- NEW, item 13 - **we-contracts: clearing an entity state.** `Effect::EntityState` only sets a key, so a State row with `on: false` has no
  contract form and stays kept.
- NOTE: the state a core act leaves on a person or a place ("groomed", "clean") is stored in the world and is in the facts of the
  next act that names him or it (we-world test `the_state_of_a_person_and_of_a_place_is_read_by_the_next_act`).
- RESOLVED (merge 3261b2d; C5): `family::actor_of` no longer falls back to `PersonId(0)`. It returns the Myself entity, else the doer of the core
  outcome's own effects, else None. With None the hooks find no staged act and lay no trace (tests
  `generic_traces_name_the_actor`, `hooks_without_an_actor_find_no_staging`). RESOLVED since (chunk r1-act-facts-fields): the outcome
  hook is told the actor and the act number, so `actor_of` is removed and the trace names the actor also with no Myself entity (test
  `generic_traces_name_the_actor`). The judge, cost and MET hooks still find the staging by the Myself entity.
- NEW, item 12 - **we-acts: typed rows of an act that becomes a long process.** The staged engine runs when the act starts. A process
  keeps only its `ActEffect` rows until the work is done, so nothing holds the family's moods and ties (and the other rows with no
  `ActEffect`) until then. They are not applied at the start: each is the gap `world.acts.social` (`<class>:going:<row>`, test
  `a_going_act_moves_no_mood_yet`; dispatched: `a_dispatched_long_act_moves_no_mood_at_its_start`). Request: a process that carries the typed outcome (or `ActEffect` variants for Mood and Tie),
  handed back when it finishes or is interrupted.
- OPEN: items 2, 3 (the kept rows above), 6, 11, 12, 13.

## r1-space-place-graph status (2026-12-25)

- RESOLVED (built and tested at 454b529): item 6 - the port `we_contracts::ports::BodyTiming`, its implementation `we_links::timing::WorldTiming`
  (over `we_links::timing::PersonTiming`: one person on a known ground, with `kind_seconds` for any `ActionKind`),
  and `things::timing(port, who)` / `violence::Timing::of(port, who)` instead of the reference constants (DECISIONS.md 64).
- OPEN, we-world: nothing in production stages `Staged::Things` or `Staged::Violence` yet. Who builds these facts must fill
  `timing` from `WorldTiming`; without it every body-timed act is a `timing` gap: the pipeline refuses it without an attempt
  (`Staged::refusal`), and we-world reports `Staged::gap` when it takes the act back (`settle_social`).
