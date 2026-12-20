# Integration v2 audit report

Source: confirmed findings of the integration v2 audit (previous single-agent integration claims not trusted). Grouped by crate, severity first (critical, major, minor). Each line: id, location, claim, fix direction. Full evidence is in the audit scratchpad logs (integ2/).

Ground truth: build, test (0 failures), clippy and determinism checks are clean (truth:G1). Open items below are behavioural, spec, test-quality and API-gap findings.

## we-body
- MAJOR truth:T1 (we-sim daily.rs:153-166 ration): body mass runs away over a year (adults 100-124 kg fat, toddler 8.8 to 26.3 kg). Ration is per local day, burn per Earth day. Fix: ration per Earth day matched to expenditure; sync phys.mass_kg to reserves.kg; add 365-day weight test.
- MAJOR life:WB-07 (needs.rs): physical ageing frozen; Body::grow_to has no caller. Fix: call from daily tick, update age, cm, BMR.
- MAJOR life:WB-08 (needs.rs, body.rs): thirst miscalibrated; permanent dehydration despite 1.3-2x water norm; children get adult norm. Working tree has uncommitted partial fix (water_norm_for); needs verification and child food portions.
- minor requests:REQ-BODY-DOC (body.rs:995): hold_in_water doc comment sits on faint_from_fight.
- minor requests:REQ-SOC-6 (we-contracts ports.rs): no body timing port; timings stay [unverified] constants.
- minor requests:REQ-RON-TOML (Cargo.toml): no ron/toml deps; toml_lite/ron_lite and embedded JSON used. Owner decision needed.
- minor requests:REQ-MIND-3-4 (we-sim time.rs:29): no minutes-since-food/drink in AgentView; two calendar sources. p.ext.last_meal/last_drink exist but are unread.
- minor requests:REQ-SIM-29-30 (we-sim daily.rs): no BodyEvent/DataGap for invalid wound row (29 open); 28 done; 30 refuted (HazardsLink applies scene hazards, but on a flat site).

## we-society
- MAJOR requests:REQ-WORLD-3 (we-world genesis.rs:252): MapPolity::facts hardcodes army 0, no wars, guard 0, law None; cause: try_polity_world errs for genesis biospheres (engine.rs:637). Fix: try_genesis_polity.
- MAJOR spec-society:SOC-1 (engine.rs:677): genesis_world always uses CivMode::Fixed(spec.tech), ignoring configured TechConfig (latent under default).
- minor truth:T3: society static over a year; 8 of 9 people have no occupation (genesis.rs:598-605 sets only head's).
- minor tests:TW-10 (polity.rs:2152): probe test is #[ignore], asserts nothing; delete or make real.
- minor requests:REQ-SIM-LAW-POLITY (we-sim law.rs:285): sentence_for/consequences are local interim rules; StateCard has no guard; no state_card_at.
- minor requests:REQ-SOC-4-6-11: only KeyedPersuader, SyntheticTargets; manipulator/tech cap are keyed draws.
- minor spec-society:SOC-4 (muster.rs:205): a muster of ~101 gets a Thousand-rank commander; rank should come from head count.
- minor spec-society:SOC-6 (civ/mod.rs:59): Stores::UNKNOWN 0.5 used in all production worlds (attach_planet only in a test).
- minor spec-society:SOC-8 (law.rs:356-372): LawCase classifies sentences by substring; fine_and_beating becomes 365-day custody (not reached in production yet).

## we-checks
- minor requests:REQ-CHECKS-1-2 (we-world tests/workspace.rs): no RawId TAG uniqueness test nor USER-tag table; overlaps exist undocumented.
- minor requests:REQ-CHECKS-4-LEDGER: AttackLedger/attack_logged unused; fights use unlogged path (we-fight kernel.rs:479-486).
- minor requests:REQ-BODY-4 (actor.rs:160): Wound has no healed/tourniquet fields; caps::bake workaround stays (bake must be kept for other factors).

## workspace
- minor truth:T5: ignored/uncovered tests: bare #[ignore] at polity.rs:2152, p4_batch_names.rs:113, nbody.rs:864; we-astro nbody feature never enabled so its tests do not run. All six ignored tests pass when run explicitly.
- minor truth:G1: ground truth clean (build, test, clippy exit 0; fingerprints reproducible; replay ok). Workarounds: dummy shim fns (process.rs:203, water.rs:371, engine.rs:846, scene.rs:2590, cataclysm/world.rs:857); 41 allow(unwrap_used), 19 allow(expect_used).

## we-world
Critical
- CRITICAL life:WB-09 (DECISIONS.md:10/14): performance misses target (2000 persons, 1 year, 60 s) by 2-3 orders of magnitude; 9-person default 365 days takes 62 s.
- CRITICAL spec-acts:ACTS-1 (dispatch.rs:237): family engines (food, craft, land, violence, exchange, talk) never run; no typed facts staged; every family act takes the generic path.
- CRITICAL spec-world:WSPEC-01 (scene.rs:964): NPC fighters never choose moves in a live fight; DefaultController unused.

Major
- MAJOR goldens:G1 (golden/genesis.json, scenes.json): after_30h and controlled_seed9 blessed in r4 with no justification; sole cause is the NPC commute (we-sim action.rs:666-672, :747); disabling it restores r3 values.
- MAJOR goldens:G4 (tests/stage_env.rs:133): fight golden pins a fight where nothing happens (no movement, strikes or wounds); root cause WSPEC-01.
- MAJOR goldens:G5 (engine.rs:269): fingerprint() silently returns ZERO on snapshot failure; scenes.json once held fight_seed5 = 0. Same in scene.rs:2587.
- MAJOR goldens:G6 (tests/genesis_full.rs:69): goldens far narrower than ARCHITECTURE 11.6 matrix; several behaviour reverts move no golden.
- MAJOR goldens:G7 (tests/stage_env.rs:208): WE_BLESS has no audit trail (any value blesses). Uncommitted check_golden/BLESS_LOG fix exists; CI guard and reviewed reasons still missing.
- MAJOR stubs:S5 (persist.rs:132): replay on open skips undecodable rows and discards input errors.
- MAJOR stubs:S6 (engine.rs:620): failed journal commit becomes a gap; advance/submit report success.
- MAJOR requests:REQ-COSMOS-10 (genesis.rs:295): cataclysm planet built with zero-population regions; line not rustfmt-ed.
- MAJOR life:WB-10: default world has 9 persons vs 300k statistical populations; --persons 2000 materialises everyone (no lazy residents).
- MAJOR spec-acts:ACTS-3 (dispatch.rs:218): EntityFacts props empty, so Prop/Tool-needing primitives (cut, eat) refuse in the world.
- MAJOR spec-acts:ACTS-4 (we-acts system.rs:482): long acts never advance or finish; no caller of advance_processes etc.
- MAJOR spec-world:WSPEC-03 (scene.rs:1069): link errors swallowed into gaps; scene continues.

Minor
- minor truth:T6: slow tests (determinism 118 s) and CLI open/replay latency (persist.rs:125-150).
- minor tests:TW-06 (determinism.rs:144): LIFE_SEED chosen by trial; working tree already replaces it with multi-seed band, uncommitted.
- minor goldens:G3: BLESS reasons: fight-status reasons explain no value; proven causes: cataclysm adapter, drink_to_satiety, commute.
- minor stubs:S16 (genesis.rs:295): cataclysm world built with empty tech epochs.
- minor stubs:S19 (engine.rs:846 etc.): dead-code shims and dropped computed values (melt_day, day_min).
- minor life:WB-12: skip and live runs diverge; jobless dependents frozen in skips (daily.rs:323-330).
- minor spec-acts:ACTS-10 (dispatch.rs:259): act registry rebuilt every act (~2.8 ms), discarding family state.
- minor spec-world:WSPEC-12 (engine.rs:692): links daily runs on UTC day, not site LocalDay.

## we-cli
- minor tests:TW-07 (tests/e2e.rs:796): sky.rs and its 3 unit tests deleted; GodView::sky_at only shape-tested.
- minor life:WB-14 (commands.rs:237): `we run` summary reports died:[] even when people died (lists controller ids only).

## we-sky
- MAJOR tests:TW-01 (tides.rs:270): bay_response untested (p3 checks, DECISIONS 18). Working tree adds tests/p3_bay.rs and proptests, uncommitted; pass obliquity 0 in saturated test.
- MAJOR spec-physics:F1 (weather/engine.rs:995): rain-moistening rule replaced by cap at wet-bulb saturation, undocumented; RH in rain drops to ~68-70%. Working tree restores spec rule; commit it and update requests/we-sky.md (items 13, 17).
- minor tests:TW-12 (tests/p4_batch_names.rs:113): perf targets #[ignore] without reason; they pass.

## we-astro
- MAJOR tests:TW-04 (orbits/mod.rs:16): nbody feature never enabled; 9 tests never run under workspace.
- minor spec-physics:F4 (stars/population.rs:720): census and rate tests use wide bands; code matches spec within 0.4%. Add 1% relative asserts.

## we-acts-material
- MAJOR spec-acts:ACTS-2 (family.rs:637): family traces and mishap wounds name PersonId(0) instead of the actor (also we-acts-social family.rs:316); wound n hardcoded 0.
- minor tests:TW-05 (trades.rs:1310): embedded_pack test behind unused feature onet-embedded (passes).
- minor requests:REQ-ACTS-MAT-ELEM (elements/ports.rs:477): element ports served only by stand-in LocalPorts; ResidueRouter unused by world.
- minor spec-acts:ACTS-8 (land/mod.rs:967): unit 'h' classes skip skill/body/quality multipliers.

## we-acts
- MAJOR requests:REQ-ACTS-MAT-3 (system.rs:32): ActFamily has no daily hook; LandStore never ticks and is lost per act.
- minor requests:REQ-ACTS-WIRE-3 (system.rs:363): ActsStore.log grows unbounded in snapshots; never drained.

## we-acts-social
- minor requests:REQ-SOC-10 (motion.rs:1498): drag still uses local model; comment stale since we-body g-aware drag_plan.
- minor spec-acts:ACTS-6 (motion.rs:1497): wade uses invented formula instead of locomotion depth_m.
- minor spec-acts:ACTS-7 (violence.rs:1132): delegated verdicts also carry law quals (latent).
- minor spec-acts:ACTS-9 (things.rs:1893): haggle auto-agrees at ask after refusals; grounds not passed.

## we-hazards
- MAJOR life:WB-06 (local/day.rs): collapses cause all violent deaths; damage rates implausibly high (9 of 200 in 60 days). Narrow fragility beta; calibration across we-sky winds and quake tables.
- MAJOR spec-body-env:SPEC5-01 (cataclysm/tests.rs:706): p5 reference goldens loosened (VEI 8 0.181 vs 0.248, seed 11 skips War); Tambora/Mw9 only upper-bounded. Goldens fine, reasons undocumented.
- minor stubs:S7 (local/consequence.rs:512): no-reignition ban masks roof-strike scale mismatch.
- minor spec-body-env:SPEC5-02 (consequence.rs:303): burning_at used only by scene fire layer; other readers treat any row as burning.
- minor spec-body-env:SPEC5-04 (consequence.rs:433): expected_lethality uses const BURIAL_DEATH, not params.
- minor spec-body-env:SPEC5-05 (consequence.rs:268): one wind fragility curve for all buildings.

## we-sim
Critical
- CRITICAL life:WB-01 (daily.rs:158): weights climb unboundedly (same root as truth:T1); actions cost no energy (effort_kcal 0).
- CRITICAL life:WB-02 (daily.rs:259): dependents run out of money and are kept alive only by offscreen_fed ration given to all NPCs; no starvation ever.

Major
- MAJOR life:WB-03: wages pile up, no household pooling or sinks.
- MAJOR life:WB-04 (hazards.rs:108): hazard dice not keyed by site; same events at all sites.
- MAJOR life:WB-05 (hazards.rs:116): lightning burns homes ~10^4x too often (catch area of full population on few homes).
- MAJOR life:WB-11: ties saturate at 100/100 live and freeze in skips.
- MAJOR spec-mind-perc:F2 (action.rs:200): no skill growth on sleep for active persons.
- MAJOR spec-mind-perc:F3 (agents.rs:87): traits None and partner_close empty in AgentView.
- MAJOR spec-mind-perc:F4 (agents.rs:92): fear never raised; raw anchor read; no flee verb.
- MAJOR spec-mind-perc:F10 (vital.rs:48): single-word names; kin-aware person_name unused.
- MAJOR spec-world:WSPEC-02 (action.rs:764): contest result discarded (let _ = won).
- MAJOR spec-world:WSPEC-04 (law.rs:294): law consequence chain is local interim rule.
- MAJOR spec-world:WSPEC-05 (action.rs:532): travel never refuses other landmass; instant move.
- MAJOR spec-world:WSPEC-06 (agents.rs:61): NPCs spend no commute time (no road_minutes).
- MAJOR spec-world:WSPEC-07 (sky.rs:131): invented indoor climate (HEARTH_C 14, auto clothing), not in DECISIONS.

Minor
- minor tests:TW-09 (sky.rs:223): room-at-rest clothing test loosened to <= 0.5 clo; model sends resting person naked at 21 C.
- minor stubs:S8 (work.rs:51): fine capped at cash silently; Late/Absent/Deduction events dropped.
- minor stubs:S11 (action.rs:796): talk tie deltas dropped; ties written before effects validated.
- minor stubs:S12 (hazards.rs:112): skipped hazard days not caught up; everyone at home.
- minor stubs:S13 (ports.rs:80): turn, knock, ring, look_out succeed with no effect.
- minor stubs:S14 (daily.rs:343): econ mutated before effects validated, no rollback.
- minor requests:REQ-LINKS-11 (state.rs:573): PopulationParams::default and no parents in make_profile.
- minor requests:REQ-WORLD-5 (we-world places.rs:89): two Address types; graph rebuilt.
- minor life:WB-13: no person-to-person trade; 10 NPC verbs only.
- minor spec-mind-perc:F12 (kin.rs:1): kin tie bases inert; doc contradicts s07.
- minor spec-world:WSPEC-08 (polity.rs:262): soldier kit hardcoded iron:spear.
- minor spec-world:WSPEC-09 (daily.rs:271): body stepped over whole day with one env.
- minor spec-world:WSPEC-10 (work.rs:29): no 'unknown' attendance branch.

## we-mind
- MAJOR spec-mind-perc:F1 (effects.rs:149): action stress dropped (MoodAxis has no Stress; dstress always 0).
- minor spec-mind-perc:F6 (mind/mod.rs:128): decay_skills never called; default decay true contradicts spec (off by default).

## we-links
- MAJOR stubs:S4 (hazards.rs:238): scene hazard harm uses Site::flat grassland and NoWeather.
- MAJOR spec-mind-perc:F5 (fight.rs:248): morale stress 0 and default MoraleConfig.
- minor stubs:S18 (process.rs:90): swallowed errors (process stop reply, room fire step).
- minor requests:REQ-LINKS-4-6-7-8-14: unknown weapons, deafness, wall losses constants, species_hands 2, air pressure.
- minor requests:REQ-WORLD-4-7 (we-world dispatch.rs:131): no SceneActor/Facts builders, hold_in_water returns ().
- minor spec-mind-perc:F7 (knowledge.rs:41): talk_share uses speech moments, not trait.
- minor spec-mind-perc:F8 (knowledge.rs:72): RumorConfig/PerceptionConfig hardcoded defaults.
- minor spec-mind-perc:F13 (attend.rs:63): no water medium_loss; 0.1 m clamp.

## we-contracts
- MAJOR requests:REQ-ACTS-2 (effect.rs:139): Effect enum lacks entity state, owner, goods obligations, etc.
- MAJOR requests:REQ-FIGHT-5-12-13-15 (fight.rs:651): env_advance lacks statuses/posture/airway; physiology kept in memo conditions.
- minor requests:REQ-CONTRACTS-1-FOLLOWUP: pairs adapters kept on ActorId maps; record decision.
- minor requests:REQ-ACTS-1 (acts.rs:80): ActFacts missing fields.
- minor requests:REQ-TRACEKEY (effect.rs:90): TraceKind coarse.
- minor requests:REQ-ACTS-MAT-5 (acts.rs:99): EntityFacts lacks food/material/tool caps.
- minor requests:REQ-BODY-2 (body.rs:238): BodyEnv lacks lux, slope, surface.
- minor requests:REQ-BODY-5 (scales.rs:188): contract BodyEventKind incomplete.
- minor requests:REQ-BODY-10 (fight.rs:644): aid takes sheets, not bodies.
- minor requests:REQ-COSMOS-PORTS (ports.rs:37): PlanetCosmos/Life ports infallible; genesis_body history-dependent.
- minor requests:REQ-COSMOS-3, REQ-COSMOS-4 (world.rs): SpeciesProfile lacks mass/sex; no vents field.
- minor requests:REQ-FIGHT-2, REQ-FIGHT-4-6-7, REQ-FIGHT-8 (fight.rs): CombatantInfo, passive_attention signal, morale rng, WeaponRecord.
- minor requests:REQ-SOC-PORT-1-2-9-12, REQ-SOC-3 (ports.rs, world.rs): Society port infallible, no lore/polity; CellInfo no resources.
- minor requests:REQ-SPACE-2-5-7-8 (space.rs:18): Place key, Address, Percept distance.
- minor spec-society:CON-1 (config.rs:673): defaults filled for owner-unset keys (mud_rain_mm Some(5.0) violates s01:608).

## we-fight
- minor requests:REQ-LINKS-3 (we-links fight.rs:204): kernel morale has no mods hook; we-links reimplements.
- minor requests:REQ-DOCS-ROUND4: round-4 changes not recorded in requests/*.md (items still listed OPEN).
- minor spec-body-env:SPEC5-03 (strike.rs:26): rear strike always unaware; signal size fixed 1.7 m.

## we-names
- minor requests:REQ-NAMES-DEC17 (spec/s05-names.md:14): says 65 meaning rows; should be 64.
- minor requests:REQ-NAMES-1-2 (approx.rs:16): approx functions unreachable for we-perception; generator_hash not in snapshot.

## we-perception
- minor requests:REQ-SIM-7 (we-sim patch.rs:1186): patch perception is interim local rule.
- minor spec-mind-perc:F9 (knowledge/bridge.rs:57): perception-to-knowledge bridge unwired.

## we-space
- minor requests:REQ-SIM-23-26-27 (we-sim hazards.rs:280): gear resync undoes ItemMoved; local grain factor; door overlays in marks not seen by observe.
- minor spec-body-env:SPEC5-06 (graph.rs:1024): path() quadratic, allocation heavy.
- minor spec-body-env:SPEC5-07 (transport.rs:12): hardcoded g 9.81, ignores planet gravity.
- minor spec-body-env:SPEC5-08 (transport.rs:87): stale doc on bicycle travel mode.

## we-planet
- minor requests:REQ-COSMOS-8 (we-cosmos assembly.rs:536): keyed Euler poles instead of planet plate velocities.
- minor requests:REQ-PLANET-6 (ARCHITECTURE.md): new Columns undocumented.

## we-cosmos
- minor tests:TW-13 (tests/chain.rs:156): subdivision-5 test ignored (passes in 6 s release).
- minor goldens:G8 (tests/golden.rs): weather part is climate-input hash only; doesn't pin weather output.
- minor requests:REQ-COSMOS-9-13-14: ARCHITECTURE still describes dropped wanderer feature; others open.
