# Requests from we-acts-social (Wave 4, spec s13)

Workarounds are local; nothing upstream was edited.

1. **we-contracts: exact trace keys.** `effect::TraceKind` has 11 coarse kinds. The families produce exact keys
   ("lock_scratches", "rope_bits", "pyre_ash", "scent_transfer" ...). Workaround: `common::Trace.kind` keeps the exact key,
   and `family::trace_kind` / `Trace::contract_kind` map it to the coarse kind. Request: a `TraceKey` (slug) next to `TraceKind`.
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
