# Requests from we-acts-material

These are upstream needs found while implementing crate we-acts-material (s12, families A). The crate builds and its tests pass without them; each one says what is worked around today.

## we-acts

1. **ActEffect has no variant for several family results.** There is no made thing with mass, count and food state (`MadeKey` and `SpecKey` only), no kcal or ml nutrition, no intoxication or poisoning, no symbolic body-care or trades deltas, and no element port calls.
   - Workaround: the families return `we_acts_material::MatEffect`. `family::lower` lowers only Time, Wound, Trace and State; the world has to route the other variants to their owners itself.
   - Request: either a `Family(SimpleValue)` passthrough variant, or typed variants for Made { spec, kg, count, at, food } and Need { kcal, ml }.
   - Pass 4 local workaround: `route::ResidueRouter` sends every residue effect to its owner (`route::Owner`: body, creature, things, port, knowledge, society) through a world `ResidueSink`. It runs port calls through an `ElementPort` and queues `Process` effects until they are due (`due(now_s)`, `cancel(actor)` for attended work). The request still stands: typed `ActEffect` variants would let the pipeline commit these effects itself.
   - The router tells the sink the class of the act each effect came from, and keeps it on a deferred effect. we-world applies the mood rows of one act as one batch under that class. OPEN: mood steps without a decided size (DECISIONS.md 26) and the other symbolic rows (state, tie, ...) are the gap `world.acts.residue`.
2. **The ActFamily hooks only see the generic `Facts`.** The full family judges (food spoilage and labels, craft materials and tool caps, land plots and herd records) need typed family facts.
   - Workaround: the adapters in `family.rs` add only the family's skill and difficulty, its duration and MET, shifts for dark, cold hands and tiredness, and its traces and injuries. The full engines (`food::judge`, `craft::judge`, `land::run_step`, ...) are public, so the world can call them directly with typed facts.
   - Request: a hook such as `fn facts_extra(&self, plan, facts) -> SimpleValue`, or an opaque per-family payload on `Facts`, so a family can carry its own typed facts through the pipeline.
   - Pass 3 local workaround: typed staging. `MaterialFamily::stage(cls, typed::Typed, seq)` puts the typed family facts on the adapter (a mutex-guarded map keyed by class and actor) before the world calls `ActsStore::attempt`. The hooks then run the full family engine: judge, cost, MET and outcome. Effects that cannot be lowered are kept as `family::Residue` (`drain_residue`). This works, but it is a side channel: the world must stage before each attempt, and a typed payload on `Facts` would still be cleaner.
3. **There is no hook for a family's persistent state or its daily tick.** LAND_ANIMALS owns `land::LandStore` and needs `land::daily` called once per world day.
   - Request: `ActFamily::daily(&self, day, ...)`, or a documented world resource slot for family stores.
   - Pass 3 local workaround: the land adapter owns the `LandStore` (`land_store`, `set_land_store`, `with_land`). `MaterialFamily::daily_to(day, weather, now_h)` ticks each missed day in order, up to 366 days, and does nothing when the store is already current. The world still has to call it once per day.

## we-contracts

4. **TraceKind is coarse (11 kinds).** The families have about 120 trace keys, which `family::trace_kind` maps onto TraceKind.
   - Request: a `TraceKind::Family(String)` or a dotted trace key, so the exact kind survives for perception.
   - RESOLVED (integration v3 round 1): `Effect::Trace.key: TraceKey`, kept by the lowering and shown in `WhereView.traces`.
5. **EntityFacts has no food state, craft material, form or tool capability fields.**
   - Workaround: the props-based adapters cannot tell a sharp knife from a blunt one.
   - Request: optional typed attachments.
   - Pass 3: covered by the same typed staging as request 2.
   - RESOLVED (integration v3 round 1, chunk r1-act-facts-fields): see the status section at the end.
8. **(new, pass 3) outcome_extra does not get the act number n.** The staged `seq` the world passes is used for the dice key, `MadeKey.n` and wound n, but it may differ from the pipeline's own `ActLogEntry.n`.
   - Request: pass `n` to `outcome_extra`, or add it to `Plan`.
   - Pass 4 local workaround: `MaterialFamily::stage_next(&ActsStore, cls, typed)` stages with `route::next_act_n(store)` (= `ActsStore.n + 1`, the number the pipeline gives the next committed roll). A test checks that the residue seq equals `ActLogEntry.n`. This only holds if the world stages immediately before the attempt.
   - RESOLVED (integration v3 round 1, chunk r1-act-facts-fields): `outcome_extra` gets `n`. `MaterialFamily::stage(cls, typed)` takes no number any more and `stage_next` is gone; the dice, `MadeKey.n`, the wound n and the residue `seq` are the hook's `n` (test `prebind_fills_the_knife_and_the_residue_has_the_act_number`).
9. **(new, pass 3) The core judge refuses before a family can bind roles.** For example, food.cut has a Grasp step bound to the instrument. With no instrument in the frame, the core refuses with ThingNone(Patient) before `judge_extra` runs, even though `food::bind` would pick the knife in hand.
   - Request: a `bind_extra(&self, plan, facts) -> BTreeMap<Role, EntityId>` hook that runs before the core step judge.
   - Workaround: the world fills the instrument role in the frame.
   - Pass 4 local workaround: `MaterialFamily::prebind(cat, frame, actor, facts)` fills the open roles with what the staged family engine binds (`typed::bound_roles`: the food binder, the body-care binder, the craft judge's tool and inputs, the land judge's patient, tool and material). A role is only added when it raises no new `frame_faults`. The world calls it before `attempt`; a `bind_extra` hook would make this automatic.

## data

6. **Resolved locally (pass 2).** The full O*NET 29.0 DWA, IWA and DWA-rule tables (2087, 332 and 203 rows) now ship in this crate under `crates/we-acts-material/data/onet/` with an `index.json` of BLAKE2b-128 hashes, in the we-core `DataPack` format. `trades::TradesPack::from_dir` / `from_pack` load them with hash checks, and the feature `onet-embedded` compiles them in (`TradesPack::embedded()`). The Russian comment lines were replaced by English ones; the titles are the original English.
   - Remaining request: the world data pack should carry the same three files and index entries, so a deployed world does not depend on this crate's source tree (`TradesPack::bundled_dir()` is only valid where the source is present).

## workspace

7. **No regex crate in the workspace.** The DWA tagging rules use Python `re.search` patterns (`\b`, groups, alternation, negative look-ahead). This crate ships a small backtracking matcher, `we_acts_material::rx::Rx`, that covers exactly the subset the rules use; it reproduces all 2087 table rows from their titles.
   - Optional request: add `regex` (it has no look-around, so `fancy-regex` would be needed) as a workspace dependency if other crates need patterns. Nothing here is blocked.

## Element subsystems (pass 4 note)

The element ports remain a contract to the fire, water and hazard subsystems. `elements::ports::LocalPorts` is a deterministic in-crate stand-in that implements every port the data names (fire.kindle/set/feed/fan/carry/quench/warm/heat/dry/light, water.draw/carry/pour/dam/dig/drain/break_ice/wallow/dry, hazard.shelter). Its fuel burn, heating with sensible and latent heat, earthworks and shelters are marked [NEW]/[unverified]. A world that has the real subsystems should implement `ElementPort` over them instead (for example over we_environ::fire::compartment).

## Integration round 1 status (2026-12-20)

- OPEN: nothing in this file was implemented upstream in this round; every local workaround named above is still in place and still needed.

## Integration round 2 status (2026-12-20)

- RESOLVED: the OffenceKind part of the material offences - `common` now maps "robbed" to `OffenceKind::Robbed`, wounded / medical harm to `Wounded` and abducted to `Abducted` (new contract variants).
- OPEN: items 1-3, 5, 8, 9 (ActEffect family variants, typed family facts, family state / daily tick, EntityFacts food / craft fields, act number in outcome_extra, role binding before the core judge) and 7 (regex crate). Too large for this round; the local workarounds stay.

## Integration round 3 status (2026-12-20)

- No item of this file was resolved in round 3; the OPEN items of round 2 stand.

## Integration v2 (we-acts-material fixer)

10. **(new) outcome_extra is not told the actor (spec-acts ACTS-2).** `ActFamily::outcome_extra(plan, degree, facts, out)` gets neither the actor nor the roll number n, and `we_acts::Facts` has no actor field. The pipeline pushes `ActEffect::Time` only after the hook has run (we-acts/src/system.rs, step 8), so the old fallback to `Time` never matched and the generic family traces and mishap wounds named `Person(0)`.
   - Local fix (family.rs): the generic path takes the actor from the core outcome's own effects in `out` (each carries `OutcomeCtx.actor`), then from a Myself entity; with neither it lays no trace and no wound. The wound n comes from a core `Made` key when there is one, else it is still 0.
   - Left open by that fix: on a fumble the core outcome often adds nothing, so a family mishap wound was dropped when the frame named no Myself entity, and its n was 0 (key acts:0) in most cases.
   - Request (we-acts): add `actor: ActorId` and `n: u64` to the `outcome_extra` call (or an `actor` field on `Facts`, filled by `ActsStore::attempt` and the process tick paths). The same change would help we-acts-social `family::actor_of`, which no longer falls back to `Person(0)` (integration v3 round 1, C5): it takes the Myself entity, else the actor of the core outcome's own effects, else returns None.
   - RESOLVED (integration v3 round 1, chunk r1-act-facts-fields): the signature is `outcome_extra(plan, degree, facts, actor, n, out)`. The generic traces and mishap wounds name `actor` and carry `n`, also with an empty core outcome and no Myself entity (test `generic_mishap_wound_hits_the_actor_with_the_act_number`); a staged act runs the staging of `actor` only (test `an_outcome_never_runs_the_staging_of_another_actor`). we-acts-social uses the same argument.
11. **(REQ-ACTS-MAT-ELEM) Element ports are not served by the world; residue routing is.**
   - RESOLVED: residue routing. we-world `dispatch/residue.rs` keeps a `ResidueRouter` in `ActsExt.router` (part of the snapshot) and implements `ResidueSink` for `WorldSink`. `Engine::settle_act` routes the residue of each staged material act, `Engine::residue_due` releases the deferred effects, and `apply_residue` applies each row to the store that owns it. A row whose owner has no store in the world yet is recorded as the gap `world.acts.residue`, not dropped silently. Do not build a second router.
   - OPEN (we-world / we-environ): the ports. No crate outside this one uses `ElementPort` or `LocalPorts`: the world passes `None` as the ports to `ResidueRouter::route` and `due`, so a `MatEffect::Port` is never called and only becomes that gap. The world also has no typed facts for the ELEMENTS family (we-world `dispatch/typed.rs` returns an error for it: water, ice, ground, fires and air of a place are not modelled). Request: implement `ElementPort` over we_environ::fire::compartment and the water model, give the family its typed facts, and pass the port to both router calls.
- Resolved here: s12 3.6.2 rate of the human hour classes (hunt, fish, herd, lead) now applies skill_mult, body_mult and (1 + q/100). Note that the fish, herd and hunt ops use the clock hours as the spec gives them, so only the step's `units` change; the catch itself is unchanged. The `onet-embedded` pack test now runs in the default test run (`TradesPack::embedded` is built under `cfg(test)` too).

## Integration v3 round 1 (chunk r1-act-facts-fields)

- RESOLVED: item 5 (REQ-ACTS-MAT-5), without attachments on `EntityFacts`. The world item record (`we_contracts::items::Item`) has no field for food state, material, form or tool quality; what it holds that these engines read is spec, kind, state, mass, grips, owner and where the thing is. The food and craft engines get these from the typed staging (merge 7c12c6e), derived from the record and the family tables. Evidence (lines of we-world `dispatch/typed.rs` unless named otherwise):
  - Food state: `food_of` (153: the state the world keeps in `ActsExt.food`, else the fresh state of the spec in the food table; a record that says broken is at least spoiled), staged as `FoodThing.food` by `food_typed` (254, 295, 314).
  - Food tools: the tool row by spec, `None` for a broken item (298).
  - Craft material, form, props and caps: `CraftThing::of` by spec (we-acts-material craft/mod.rs:66), called by `craft_typed` (398, 435) with the in-hand, broken and wet flags, the owner and the grips of the item (436-440); a lit thing gives its heat (441).
  - An act that is not staged takes the props-only generic path. There a broken thing has lost its tool props (`ActsCatalog::thing_props`, we-acts catalog.rs:513, DECISIONS 30), so a broken knife does not cut on either path.
  - Tests: we-world `a_broken_knife_is_no_food_tool` (typed facts and generic props), `a_broken_knife_does_not_cut_on_the_generic_path`; we-acts `a_broken_thing_loses_its_tool_props`, `a_broken_knife_does_not_cut`.
- OPEN, not part of item 5, because the world does not model it:
  - Elements: water, ice, ground, fires and air of a place. `material_typed` refuses the family (544; item 11).
  - Land: the land store is not part of the world state, so the family is refused too (547; items 2 and 3).
  - Body care and trades are staged (`body_care_typed` 477, `trades_typed` 501), but they name tools and materials in a vocabulary the item records do not carry ("cloth", "blade"). Those facts stay unknown and never forbid the act.
  - Edge quality short of broken. No record says a tool is blunt. The craft engine lifts the caps of a thing with the mark `sharp`, but `craft_typed` sets no `CraftThing.marks`, and the marks a craft act leaves (`mark:sharp`, `mark:glued`...) are not kept: on an existing thing they become the gap `world.acts.residue`, and the ones a new thing is made with (`MadeThing.tags`, `mark:raw`...) are dropped by `make_thing` (dispatch/residue.rs) without a gap. The open state `sharpened` of the core class `sharpen` is stored, but the typed engines do not read it.
- RESOLVED: items 8 and 10 (spec-acts:ACTS-2). The hook is `outcome_extra(plan, degree, facts, actor, n, out)` (we-acts system.rs:65, called at 582 with the actor and the number of the attempt).
  - Staged acts: the staging is looked up by `actor` and its things, wounds and residue carry `n` (tests `an_outcome_never_runs_the_staging_of_another_actor`, `prebind_fills_the_knife_and_the_residue_has_the_act_number`).
  - Generic path: the traces and the mishap wound name `actor` and the wound carries `n`, also with an empty core outcome and no Myself entity (tests `generic_traces_name_the_actor_without_a_myself_entity`, `generic_mishap_wound_hits_the_actor_with_the_act_number`).
  - A core wound on the patient (DECISIONS 29) does not make the patient the actor (test `a_core_wound_on_the_patient_does_not_make_the_patient_the_actor`).
  - Through the pipeline: we-acts `a_family_hook_is_told_the_actor_and_the_act_number`.
