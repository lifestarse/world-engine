# External review (owner, 2026-12-21) — every item OPEN until fixed and verified

The coordinator must fix each item below at the root (or prove it wrong with evidence), and mark it RESOLVED with the commit-visible change. Items already fixed are marked NOTE.

## A. Goldens
- A1 OPEN: genesis.json and scenes.json were re-blessed in r1–r4 without recorded reasons (BLESS_LOG.md says so). Re-derive: regenerate each golden only after explaining every changed field in BLESS_LOG.md.
- A2 OPEN: we-world scene.rs (~964-966) skips NPC actions whenever fight_live() is true; DefaultController is used only in we-fight tests. The fight_seed5 golden (stage_env.rs) therefore pins a fight in which NPCs never choose moves. Make NPCs act in fights (DefaultController or the NPC chooser), add a test that an NPC opponent moves, then re-bless with a reason.

## B. Silent error swallowing / fake-zero fallbacks
- B1 RESOLVED (131d8e8, fix 5c95c4b + fe61334): Engine::fingerprint returns Result<Hash128, EngineError> (no ZERO fallback); moment_print/scene_log/save_point/settle/run_mode/rollback/replay propagate the error, ControlError::Engine keeps the typed error and we-cli/serve report its code; DECISIONS.md 20; tests an_unserializable_world_has_no_fingerprint, control_engine_errors_keep_the_engine_code (revert proofs).
- B2 RESOLVED (3adb700, fix 91c8d1e + 485e558 + e18a1ce): replay decodes every world row (an undecodable one is LoadError::Replay "row <seq>: ..."), no `let _ =` left in apply_input: attach/detach/observe/autopilot/admit/watch, session checks and the scene/planned request outcome vs the logged SceneOpened all fail the open with the row seq; tests a_world_row_that_does_not_decode_fails_the_open, a_logged_input_that_no_longer_applies_fails_the_open, a_session_input_without_a_session_fails_the_open, a_scene_request_whose_outcome_differs_on_replay_fails_the_open (revert proofs).
- B3 RESOLVED (b555fc3, fix 13af12e): run_mode/submit return Err(EngineError::Commit / ControlError::Commit) on a failed journal commit (no world.commit gap); the engine is degraded and every input refuses until a commit succeeds; tests a_failed_journal_commit_fails_advance_and_refuses_inputs_until_a_commit_succeeds, a_failed_journal_commit_fails_submit.
- B4 RESOLVED (c86e5a7, fix ea0bf7e): a reg.resolve error now fails the scene via fail_scene (SceneFailed row, StepReport::failed, end SCENE_FAILED) instead of a gap + Vec::new(); test a_link_error_fails_the_scene_loudly.

## C. Stubbed / disconnected core paths
- C1 OPEN: we-world dispatch.rs:~218 and ~318 always set props: Vec::new(); ~252 rebuilds FamilyRegistry::standard() per act (build once per world). we-acts advance_processes is never called outside we-acts tests — wire multi-step processes into the world loop. PARTLY (60efba1, fix 93e2477/76bb369): the props part is fixed. thing_facts builds props, mass, owner and mine from the item record (spec-acts:ACTS-3). PARTLY (68e7e09, fix c9c7324 + bd6c9ad): the registry part is fixed. ActsSetup (registry, catalogue, free classes) is built once per engine in genesis/open_with and shared as Arc, and dispatch no longer calls FamilyRegistry::standard() per act (spec-acts:ACTS-10). Tests a_free_act_reads_the_family_state_of_the_engine_registry (revert proof) and free_acts_give_the_same_world_across_a_reopen. Still OPEN: advance_processes is not wired into the world loop.
- C2 RESOLVED (3c27cdc, fix 89f0cad): MapPolity::facts now reads army, guard, law, conscription, food, wars and allies from the we-society polity simulator (try_genesis_polity + facts_of, matched by capital cell); years before home year return None -> sim.polity.unavailable; test polity_facts_come_from_the_polity_simulator.
- C3 RESOLVED (098fd19, fix b90570a): scene hazards now use the real site (st.hazard_site or hz::site_of) and the weather oracle in crates/we-links/src/hazards.rs, reporting gaps hazards.no_site / hazards.no_weather; no Site::flat/NoWeather stand-in outside tests; verified by we-links --lib t_world 23/23.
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
- E1 RESOLVED (9bf18d4, fix b2d5ecb): requests/we-world.md round-3 item 10 now NOT MET, with a v3 status section of measured user-CPU numbers (9 people ~150 s/year, 200 people ~850 s/year, 2 000 people ~57 000 s/year, ~960x the 60 s target); documentation only, the speed itself stays open as life:WB-09.
- E2 OPEN: we-sim changes intentionally break we-world goldens (see requests/we-sim.md); re-bless only with per-field reasons in BLESS_LOG.md after the we-world side is updated.
