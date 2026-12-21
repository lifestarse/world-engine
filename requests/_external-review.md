# External review (owner, 2026-12-21) — every item OPEN until fixed and verified

The coordinator must fix each item below at the root (or prove it wrong with evidence), and mark it RESOLVED with the commit-visible change. Items already fixed are marked NOTE.

## A. Goldens
- A1 OPEN: genesis.json and scenes.json were re-blessed in r1–r4 without recorded reasons (BLESS_LOG.md says so). Re-derive: regenerate each golden only after explaining every changed field in BLESS_LOG.md.
- A2 OPEN: we-world scene.rs (~964-966) skips NPC actions whenever fight_live() is true; DefaultController is used only in we-fight tests. The fight_seed5 golden (stage_env.rs) therefore pins a fight in which NPCs never choose moves. Make NPCs act in fights (DefaultController or the NPC chooser), add a test that an NPC opponent moves, then re-bless with a reason.

## B. Silent error swallowing / fake-zero fallbacks
- B1 RESOLVED (131d8e8, fix 5c95c4b + fe61334): Engine::fingerprint returns Result<Hash128, EngineError> (no ZERO fallback); moment_print/scene_log/save_point/settle/run_mode/rollback/replay propagate the error, ControlError::Engine keeps the typed error and we-cli/serve report its code; DECISIONS.md 20; tests an_unserializable_world_has_no_fingerprint, control_engine_errors_keep_the_engine_code (revert proofs).
- B2 OPEN: we-world persist.rs:~132-134 silently skips undecodable event rows during replay; ~159-202 discard replay errors with `let _ =`. Surface them (error or explicit corruption report).
- B3 RESOLVED (b555fc3, fix 13af12e): run_mode/submit return Err(EngineError::Commit / ControlError::Commit) on a failed journal commit (no world.commit gap); the engine is degraded and every input refuses until a commit succeeds; tests a_failed_journal_commit_fails_advance_and_refuses_inputs_until_a_commit_succeeds, a_failed_journal_commit_fails_submit.
- B4 RESOLVED (c86e5a7, fix ea0bf7e): a reg.resolve error now fails the scene via fail_scene (SceneFailed row, StepReport::failed, end SCENE_FAILED) instead of a gap + Vec::new(); test a_link_error_fails_the_scene_loudly.

## C. Stubbed / disconnected core paths
- C1 OPEN: we-world dispatch.rs:~218 and ~318 always set props: Vec::new(); ~252 rebuilds FamilyRegistry::standard() per act (build once per world). we-acts advance_processes is never called outside we-acts tests — wire multi-step processes into the world loop. PARTLY (60efba1, fix 93e2477/76bb369): the props part is fixed. thing_facts builds props, mass, owner and mine from the item record (spec-acts:ACTS-3). Still OPEN: the FamilyRegistry::standard() rebuild per act, and advance_processes is not wired into the world loop.
- C2 RESOLVED (3c27cdc, fix 89f0cad): MapPolity::facts now reads army, guard, law, conscription, food, wars and allies from the we-society polity simulator (try_genesis_polity + facts_of, matched by capital cell); years before home year return None -> sim.polity.unavailable; test polity_facts_come_from_the_polity_simulator.
- C3 RESOLVED (b90570a, re-verified on fix/we-world-verify-closed): hazards.rs:~238-243 resolves scene hazards with Site::flat(Biome::Grassland) and &NoWeather. Use the real site and weather. Now: the scene hazard code lives in crates/we-links/src/hazards.rs; scene_start uses st.hazard_site or hz::site_of(planet) and the weather oracle (hazard_hours, month_climate); a missing site or weather is reported as gap hazards.no_site / hazards.no_weather and harm_step returns early with no site. No Site::flat/NoWeather stand-in remains outside tests. Tests: we-links --lib t_world (23/23).
- C4 RESOLVED (fec02df, fix 40bc44e): `we run` now reports `deaths` for everyone who died, built from the committed sim.person_died rows in the run's seq window via GodView::deaths (Corrupt on an undecodable row); the controller-id list is renamed `controlled_died`; test a_run_reports_everyone_who_died_not_only_controlled_people.
- C5 OPEN: we-acts-social family.rs:206 and :316 fall back to PersonId(0) (we-acts-material was fixed in 4db2e32). Fix the same way.
- C6 OPEN: we-sim action.rs:862 `let _ = won;` (comment says superseded by contest_after) — remove dead value or use it.
- C7 OPEN: we-body body.rs:~995-1027 minor audit note (hold_in_water separate from faint_from_fight) still applies.

## D. Test weakening / spec deviations / probes
- D1 NOTE: we-sky wet-bulb cap was reverted to the p4 3.12 rule in dc8efdb-era work (already done).
- D2 NOTE: we-hazards loose bounds tightened in a590f36 (already done).
- D3 OPEN: we-sim sky.rs relaxes the resting room-temperature check to dress_clo(21.0, 1.0, INDOOR_WIND_M_S) <= 0.5. Restore the spec check or justify with a DECISIONS entry.
- D4 OPEN: assertion-free probe tests (zz_probe_slices, zz_probe_npc) — make sure none remain anywhere.
- D5 RESOLVED (131d8e8, fix 5c95c4b + fe61334): all listed shims deleted (engine.rs _kind/_row, scene.rs _session, we-links process.rs _bearing, water.rs _fire_id_used, hazards.rs const _, we-hazards cataclysm/world.rs _physics_used); no allow(dead_code) left in we-world/we-links/we-hazards/we-sim src; workspace builds with no warnings.

## E. Status honesty
- E1 OPEN: requests/we-world.md:~126 marks the performance target PARTLY although the audit shows it misses by orders of magnitude. Mark it NOT MET with the measured numbers.
- E2 OPEN: we-sim changes intentionally break we-world goldens (see requests/we-sim.md); re-bless only with per-field reasons in BLESS_LOG.md after the we-world side is updated.
