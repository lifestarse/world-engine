# External review (owner, 2026-12-21) — every item OPEN until fixed and verified

The coordinator must fix each item below at the root (or prove it wrong with evidence), and mark it RESOLVED with the commit-visible change. Items already fixed are marked NOTE.

## A. Goldens
- A1 OPEN: genesis.json and scenes.json were re-blessed in r1–r4 without recorded reasons (BLESS_LOG.md says so). Re-derive: regenerate each golden only after explaining every changed field in BLESS_LOG.md.
- A2 OPEN: we-world scene.rs (~964-966) skips NPC actions whenever fight_live() is true; DefaultController is used only in we-fight tests. The fight_seed5 golden (stage_env.rs) therefore pins a fight in which NPCs never choose moves. Make NPCs act in fights (DefaultController or the NPC chooser), add a test that an NPC opponent moves, then re-bless with a reason.

## B. Silent error swallowing / fake-zero fallbacks
- B1 OPEN: we-world engine.rs:~269-274 and scene.rs:~2585-2588 return Hash128::ZERO when snapshot serialization fails. Return an error instead.
- B2 OPEN: we-world persist.rs:~132-134 silently skips undecodable event rows during replay; ~159-202 discard replay errors with `let _ =`. Surface them (error or explicit corruption report).
- B3 OPEN: engine.rs:~622-624 turns a failed journal commit into a gap and returns a normal StepReport. A failed commit must be an error.
- B4 OPEN: scene.rs:~1069-1075 swallows reg.resolve(...) errors into a gap and continues with Vec::new().

## C. Stubbed / disconnected core paths
- C1 OPEN: we-world dispatch.rs:~218 and ~318 always set props: Vec::new(); ~252 rebuilds FamilyRegistry::standard() per act (build once per world). we-acts advance_processes is never called outside we-acts tests — wire multi-step processes into the world loop.
- C2 OPEN: we-world genesis.rs:~252-267 MapPolity::facts hardcodes army 0, guard 0, empty wars/allies, law None, food_months None. Derive them from we-society state.
- C3 RESOLVED (b90570a, re-verified on fix/we-world-verify-closed): hazards.rs:~238-243 resolves scene hazards with Site::flat(Biome::Grassland) and &NoWeather. Use the real site and weather. Now: the scene hazard code lives in crates/we-links/src/hazards.rs; scene_start uses st.hazard_site or hz::site_of(planet) and the weather oracle (hazard_hours, month_climate); a missing site or weather is reported as gap hazards.no_site / hazards.no_weather and harm_step returns early with no site. No Site::flat/NoWeather stand-in remains outside tests. Tests: we-links --lib t_world (23/23).
- C4 OPEN: we-cli commands.rs:~237 only records ControlledPersonDied in `died`; NPC deaths are missing from `we run`'s summary.
- C5 OPEN: we-acts-social family.rs:206 and :316 fall back to PersonId(0) (we-acts-material was fixed in 4db2e32). Fix the same way.
- C6 OPEN: we-sim action.rs:862 `let _ = won;` (comment says superseded by contest_after) — remove dead value or use it.
- C7 OPEN: we-body body.rs:~995-1027 minor audit note (hold_in_water separate from faint_from_fight) still applies.

## D. Test weakening / spec deviations / probes
- D1 NOTE: we-sky wet-bulb cap was reverted to the p4 3.12 rule in dc8efdb-era work (already done).
- D2 NOTE: we-hazards loose bounds tightened in a590f36 (already done).
- D3 OPEN: we-sim sky.rs relaxes the resting room-temperature check to dress_clo(21.0, 1.0, INDOOR_WIND_M_S) <= 0.5. Restore the spec check or justify with a DECISIONS entry.
- D4 OPEN: assertion-free probe tests (zz_probe_slices, zz_probe_npc) — make sure none remain anywhere.
- D5 OPEN: dead-code suppression shims at we-world engine.rs:~846-851, scene.rs:~2590-2591, we-links process.rs:~203, we-links water.rs:~371, we-hazards cataclysm/world.rs:~857. Delete the dead code or use it; no allow(dead_code) shims.

## E. Status honesty
- E1 OPEN: requests/we-world.md:~126 marks the performance target PARTLY although the audit shows it misses by orders of magnitude. Mark it NOT MET with the measured numbers.
- E2 OPEN: we-sim changes intentionally break we-world goldens (see requests/we-sim.md); re-bless only with per-field reasons in BLESS_LOG.md after the we-world side is updated.
