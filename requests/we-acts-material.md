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
   - RESOLVED (merge 3261b2d, integration v3 round 1): `Effect::Trace.key: TraceKey`, kept by the lowering and shown in `WhereView.traces`.
5. **EntityFacts has no food state, craft material, form or tool capability fields.**
   - Workaround: the props-based adapters cannot tell a sharp knife from a blunt one.
   - Request: optional typed attachments.
   - Pass 3: covered by the same typed staging as request 2.
   - PARTLY RESOLVED (integration v3 round 1, chunk r1-act-facts-fields): food state, material, form and caps by spec, broken tools, and a knife whetted with the core class `sharpen` or with `craft.sharpen`. The rest of edge quality stays OPEN under this item; see the status section at the end.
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
11. **(REQ-ACTS-MAT-ELEM) Element ports and residue routing in the world.**
   - RESOLVED: residue routing. we-world `dispatch/residue.rs` keeps a `ResidueRouter` in `ActsExt.router` (part of the snapshot) and implements `ResidueSink` for `WorldSink`. `Engine::settle_act` routes the residue of each staged material act, `Engine::residue_due` releases the deferred effects, and `apply_residue` applies each row to the store that owns it. A row whose owner has no store in the world yet is recorded as the gap `world.acts.residue`, not dropped silently. Do not build a second router.
   - RESOLVED (chunk r1-family-state-world): the ports. we-world `dispatch/elements.rs` implements `ElementPort` (`WorldPorts`) over `we_environ::fire` and the water laws of we-links, with its store in `ActsExt.elements`, and both router calls get it (DECISIONS 46). `PortCall` carries `actor` and `place`; `elements::bind` names the things (DECISIONS 45). The sink hears of a served call only through `port_reply`, and of an unserved one only through `apply` with the owner `Port`.
   - RESOLVED (chunk r1-family-state-world): the typed facts of the ELEMENTS family, we-world `dispatch/elements_typed.rs`. The family judges a staged act alone, and `staged_outcome` drops the core effects the ports own (DECISIONS 43).
   - OPEN (we-world): facts the world does not have. An act that hangs on one is not staged, takes the generic path and records `world.acts.typed`: frozen ground (all digging outdoors), ice and its thickness, lying snow, mud and standing water, cover at a place that states none and has no finished shelter, the temperature of open water (dam, drain), its depth and flow without a planet model, the water supply of a building, and indoors the hearths a scene derives, ovens and forges. An act that would be refused whatever these facts are is staged and refused.
   - RESOLVED (chunk r1-family-state-world): the length of the acts that heat (work of the kind "energy": `el.boil`, `el.melt_snow`, `el.heat_thing`). They were billed the 60 s of a class without seconds, and nothing read `PortReply.seconds`. The world now asks the port at staging and gives the answer as `ElFacts.heat_s` (DECISIONS 46).
   - RESOLVED (chunk r1-family-state-world): the walk of `el.carry_water`, `el.carry_fire` and `el.shelter` to another place is part of the act (`ElFacts.move_s`, DECISIONS 46; tests `the_walk_is_part_of_the_time`, we-world `carrying_to_the_field_takes_the_walk`).
   - RESOLVED (chunk r1-family-state-world): the re-check of a long act that heats (`el.boil`, `el.melt_snow`, `el.heat_thing`) asks for the fire of the place and stops the act without it (DECISIONS 43; we-world `a_boiling_stops_when_the_fire_goes_out`).
   - OPEN: `el.warm_self` has no step that heats, so it goes on without its fire. An act that heats and is broken off gives no heat at all, not even that of the time the fire burned.
   - OPEN: an ordinary `wet` step (the generic path, food and craft) sets the state `wet` and stores no `Item.soak`, so nobody knows how much water is in the thing, and `el.dry` and `el.kindle` with it fail with `no_env`.
   - OPEN (the ports): the key steps of warm_self and carry_fire do not name the fire, so the port takes the fire of the place; fuel from the materials of the place; fires of buildings, grass and bodies; the power of a held torch (its burn time is not in the view); the cooling of stored water; the effect of warmth and cover on a body (`fire.warm` of warm_self only reports the power of the fire; the heat reaches no body and is the gap `world.acts.element`); the `FireScene` of a scene does not show the act-made fires of the store, and the store does not hold the hearths and fires of a scene.
   - OPEN (the ports): without a planet model the water temperature of a place is unknown, so drawing there fails with `no_env`. So does drawing from a well or a spring in any world: the temperature of ground water is not modelled (no place of a site has such a tag today).
- Resolved here: s12 3.6.2 rate of the human hour classes (hunt, fish, herd, lead) now applies skill_mult, body_mult and (1 + q/100). Note that the fish, herd and hunt ops use the clock hours as the spec gives them, so only the step's `units` change; the catch itself is unchanged. The `onet-embedded` pack test now runs in the default test run (`TradesPack::embedded` is built under `cfg(test)` too).

## Integration v3 round 1 (chunk r1-act-facts-fields)

Merged into main in fb45ab9 (2026-12-25): items 8 and 10 (spec-acts:ACTS-2) are RESOLVED, item 5 (REQ-ACTS-MAT-5) is only PARTLY RESOLVED, its open parts are listed below; `wecargo test --workspace --no-fail-fast` on the merged tree: 3324 passed, 0 failed, 3 ignored.

- PARTLY RESOLVED: item 5 (REQ-ACTS-MAT-5), without attachments on `EntityFacts`. Edge quality, the item's own example, is covered only in part (next bullet). The world item record (`we_contracts::items::Item`) has no field for food state, material, form or tool quality; what it holds that these engines read is spec, kind, state, mass, grips, owner and where the thing is. The food and craft engines get these from the typed staging (merge 7c12c6e), derived from the record and the family tables. Evidence (functions of we-world `dispatch/typed.rs` unless named otherwise):
  - Food state: `food_of` (the state the world keeps in `ActsExt.food`, else the fresh state of the spec in the food table; a record that says broken is at least spoiled), staged as `FoodThing.food` by `food_typed`.
  - Food tools: the tool row by spec, `None` for a broken item (`food_typed`). `FoodThing.grips` is the hands that hold the thing, so a two-handed tool in both hands is usable for the act.
  - Craft material, form, props and caps: `CraftThing::of` by spec (we-acts-material craft/mod.rs), called by `craft_typed` with the in-hand, broken and wet flags, the owner and the grips of the item; a lit thing gives its heat.
  - Broken craft tools: the flag `CraftThing.broken` alone did not keep the craft engine from using them. Now `CraftThing::cap` gives None for a broken thing (tool, further tools and vessel), a broken thing named as the instrument is refused (`things.no_tool`), and broken bellows do not count (`craft_typed`).
  - An act that is not staged takes the props-only generic path. There a broken thing has lost its tool props (`ActsCatalog::thing_props`, DECISIONS 40), so a broken knife does not cut on either path.
  - Tests: we-world `a_broken_knife_is_no_food_tool` (typed facts and generic props), `a_broken_knife_does_not_cut_on_the_generic_path`, `a_broken_whetstone_does_not_polish`, `a_broken_craft_tool_does_not_work`, `dough_is_kneaded_on_the_plank_in_both_hands`; we-acts `a_broken_thing_loses_its_tool_props`, `a_broken_knife_does_not_cut`; we-acts-material `a_broken_tool_gives_no_cap`, `teeth_do_not_take_the_place_of_a_broken_knife_that_was_named`, `both_hands_on_a_two_handed_tool_are_usable_for_the_act`.
- Edge quality short of broken (item 5), covered in part. s12 3.3.2 lifts every cap of a thing with the mark `sharp` (x1.15, at most 1.2), and `CraftThing::cap` applies it.
  - RESOLVED, whetted with the core class `sharpen`: the rule leaves the open state `sharpened` (we-acts rules.tsv:12), and the world keeps it in `entity_states`. `craft_typed` puts the mark `sharp` on a thing in that state, so its caps and the tool quality of the act are higher than before the whetting (we-world test `a_whetted_knife_has_a_sharper_edge`). No contract field was missing.
  - RESOLVED, whetted with the family class `craft.sharpen`: its mark (`MatEffect::State`, key `mark:sharp`) is applied as the open state `sharpened` (dispatch/residue.rs `whet`), after the act contract, whose step `exert_force` leaves `moved`. The edge cap is x1.15 after it, for a plain knife and for one already whetted (we-world test `craft_sharpen_sharpens_a_plain_and_a_whetted_knife`).
  - OPEN: the other marks of the craft family on an existing thing (`mark:polished`, `mark:mended`, `mark:spoiled`...) have no store in the world and become the gap `world.acts.residue`. The marks a new thing is made with (`MadeThing.tags`, `mark:raw`...) are dropped by `make_thing` (dispatch/residue.rs) without a gap. Request (we-world): a store for the marks of a thing, read by `craft_typed`.
  - OPEN: a long whetting in a scene whose actor slows down after its start (his tempo falls). The residue is due by the tempo of the start (`settle_act`, `left_s`), the contract comes when the work is done (`advance_acts`), so the state `moved` can land after `sharpened` and replace it. Any staged long act has its residue early in that case. Request (we-world): release the held residue at the end of its process.
  - OPEN: a thing has one open state: a whetted knife that is then cleaned or heated is `clean` or `hot`, and no longer `sharpened`. The same store of marks would keep the edge.
  - OPEN: no record says a tool is blunt or worn: a tool that was never whetted has the plain caps of its table row.
- OPEN, not part of item 5, because the world does not model it (the open part of item 5 is the edge quality above):
  - Elements: staged since chunk r1-family-state-world, but for the facts the world lacks (item 11).
  - Land: the field work and the threshing are staged since chunk r1-family-state-world (below); the other land classes are not staged and take the generic path.
  - Body care and trades are staged (`body_care_typed`, `trades_typed`), but they name tools and materials in a vocabulary the item records do not carry ("cloth", "blade"). Those facts stay unknown and never forbid the act.
- RESOLVED: items 8 and 10 (spec-acts:ACTS-2). The hook is `outcome_extra(plan, degree, facts, actor, n, out)` (we-acts system.rs:65, called at 582 with the actor and the number of the attempt).
  - Staged acts: the staging is looked up by `actor` and its things, wounds and residue carry `n` (tests `an_outcome_never_runs_the_staging_of_another_actor`, `prebind_fills_the_knife_and_the_residue_has_the_act_number`).
  - Generic path: the traces and the mishap wound name `actor` and the wound carries `n`, also with an empty core outcome and no Myself entity (tests `generic_traces_name_the_actor_without_a_myself_entity`, `generic_mishap_wound_hits_the_actor_with_the_act_number`).
  - A core wound on the patient (DECISIONS 39) does not make the patient the actor (test `a_core_wound_on_the_patient_does_not_make_the_patient_the_actor`).
  - Through the pipeline: we-acts `a_family_hook_is_told_the_actor_and_the_act_number`.

## Integration v3 round 1 (chunk r1-family-state-world)

- Status of this section: the workspace with all its targets builds without warnings at 283626d (the merge of main of 2026-12-25 included). The tests of the changed crates and of their dependents ran there: 2962 passed, 3 failed, and the 3 were the fingerprint goldens. They move only by `SNAPSHOT_FORMAT` 11 -> 12; the 22 keys were re-blessed in c222104 (reasons in BLESS_LOG.md), and the golden tests pass with them.
- RESOLVED in code: REQ-ACTS-MAT-3 (state / load_state / daily of LAND_ANIMALS; see requests/we-acts.md). `daily` does not tick an empty land store, so a world that never used the land keeps no family state and saves as before. A stored state that does not decode is kept unchanged and reported by `take_state_fault`; until a state that decodes is loaded, `stage` refuses land acts (the world records the gap `world.acts.stage`) and `daily` ticks nothing (DECISIONS 48; test `a_land_store_that_does_not_decode_takes_no_act_and_no_day`).
- PARTLY: item 11 (REQ-ACTS-MAT-ELEM). The residue routing, the ports and the staging are done (see item 11). OPEN: the facts the world lacks, listed there.
- RESOLVED in code: item 9 for staged land and elements acts. The core judge refused `land.plow` before the land engine was asked; `ActFamily::judges_alone` lets the engine decide (DECISIONS 43).
- OPEN: only plow, sow, plant, weed, reap and thresh of LAND_ANIMALS are staged. Their facts have gaps of their own, which today never forbid or qualify the act (`land_typed`): the ground knows the rain and snow of the hour (DECISIONS 50), but not ice, frozen ground or what lies there from before, the owner of the place is not told, so work on another's field is no offence unless the land store itself has an owner or a claim, and the richness and the wet days of the ground are the plain values 1 and 0.
- OPEN: an item record has no field for the numeric notes of a made thing (`MadeThing.notes`, such as `lot` and `grain_kg`). Each is the gap `world.acts.residue`, so sheaves do not know the lot they came from (we-world test `the_notes_of_a_made_thing_are_gaps`). `lot_of` finds the lot by the mass of the sheaves instead, and threshing is not staged when none fits (DECISIONS 50).
