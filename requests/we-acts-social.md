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
