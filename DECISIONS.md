# Owner decisions (2026-12-19) — answers to ARCHITECTURE.md §14 open questions

The owner asked for a pure world engine, bold and complete, no book. Defaults chosen:

1. s04 society parts C–F: a reader pass writes spec/s04b-society-rest.md before we-society is built. Until then use the Emergent fallback.
2. Wanderer / WorldLaws / anchoring / star tube: DROPPED (book canon). No feature flag.
3. No Python bit-compatibility. One RNG scheme (we-core). Golden vectors are regenerated in Rust.
4. Keep 23 crates as designed.
5. blake2 and libm are approved.
6. Reference physiological tables live in we-checks, as the architecture says.
7. Names: language-agnostic, procedural, Latin orthography in v1. No Russian plugin, no Earth real-name bank.
8. Storage: JSON-lines segments + snapshots, uncompressed. Approved.
9. One simulated planet per world in v1.
10. Genesis: one Active settlement with lazy residents, the rest Statistical. Performance target: a settlement of ~2,000 people, 1 simulated year in under 60 s on one core at day resolution with minute-resolution LOD around observed agents.
11. [NEW] mechanics: IMPROVED behaviour is the default (not Python parity). Known Python bugs are fixed, not reproduced.
12. External data packs (O*NET, Wikidata): not used in v1. Generate procedurally or embed small hand-written tables. Data already in the Python tree under sim/acts/data/sources may be embedded if its license file permits.
13. Epoch: GenesisSpec default = a planet at about 4.6 Gyr host-star age, civilisation era chosen by config (default: pre-industrial agrarian).
14. Unverified numbers: keep, mark `// [unverified]`.
15. Single-threaded v1.

## Decisions 2026-12-20 (owner delegated: "decide these yourself")

16. **Materials table (s09 3.19): 87 rows, 25 wood_* rows is correct.** The reference data file has exactly 87/25 and nothing was lost when it was embedded; the "90/26" in the spec was a miscount. we-environ keeps asserting 87/25 (build.rs + tests). Spec s09 3.19 corrected.
17. **Meaning list (s05 2.5): 64 rows is correct.** The Python file has 65 lines because the first is a CSV header. Row order stays part of the RNG contract. Spec s05 2.5 corrected.
18. **Tides, Fundy-shaped bay gain (p3 §6): the engine uses each planet's own surface gravity and its own M2 frequency, never a hard-coded 9.81.** Physical consistency for generated planets matters more than reproducing a number that was computed for Earth with a rounded g. Consequences:
    - 2.4396 is the value of the formula for g = 9.81 m/s² and Earth's M2 frequency. It stays as a *formula check*: a test that calls the bay response with g = 9.81 and Earth M2 and expects 2.4396 (relative tolerance 1e-4).
    - In a generated system the gain is whatever its own g and ω give (2.4362 for the test system with g = 9.8199). Tests for that are computed by calling the same formula, not by copying a number.
    - Standard gravity G0 = 9.80665 m/s² (we-sky weather::physics) remains only a unit for expressing gravity in "g", never a substitute for the planet's own value.

## Decisions 2026-12-21 (made in chunk cataclysm-inputs under the 2026-12-20 delegation; owner to confirm)

19. **Society tech tier -> cataclysm tech epoch (p5 2.3, stubs:S16).** The spec says the tech epochs come from the society subsystem but defines no mapping from a TechTier to the epoch numbers. Until it does, we-world `genesis::tech_epoch` uses:
    - **Modern**: the TECH of the p5 tests, the Earth reference of p5 3.3: 4000 warheads of 100 kt at 0.02 nuclear wars a year, 400 reactors, 2 orbital stations of 420 t, bio-lab index 1, grid index 1, epidemic spread 20 000 km/yr, sky survey on.
    - **Neolithic, Bronze, Iron, Medieval, EarlyModern, Industrial**: the p5 default epoch (no warheads, reactors, stations or bio-labs, no sky survey, spread 1000 km/yr). Industrial gets no technogenic hazards: the 1945+ Earth reference only starts at Modern.
    - **Asteroid deflection** stays 0 for every tier (no tier names a deflection capability).
    - **Horizon**: the society's tech timeline is turned into epochs for `TECH_HORIZON_YEARS = 1000` years from the genesis year; past it the schedule falls back to the p5 default epoch (`tech_at`), so a long run loses technogenic hazards after 1000 years.
    - A timeline step at or before the start year sets the starting tier; steps must be in ascending year order (an error otherwise).
    All numbers are `[unverified]`. A graded mapping (Industrial with reactors only, per-tier spread speeds, deflection from a space-capable tier) is a possible later refinement and would move the genesis goldens.

## Decisions 2026-12-21 (integration v3, we-world)

20. **The engine never reports a zero fingerprint; a world that cannot be fingerprinted is an error (ARCHITECTURE.md 9.3 signatures changed, external review B1 / finding goldens:G5).** `Engine::fingerprint` returned `Hash128::ZERO` when the snapshot did not serialize, and a zero golden was blessed that way. Now:
    - `Engine::fingerprint(&self) -> Result<Hash128, EngineError>` (was `-> Hash128`): the snapshot error comes back.
    - `Engine::save_point(&mut self) -> Result<EventSeq, EngineError>` (was `Result<EventSeq, StoreError>`): a world without a fingerprint has no save point, and nothing is emitted.
    - `Engine::advance / step / run_until_decision -> Result<StepReport, EngineError>` (was `-> StepReport`): the scene moment fingerprint (`moment_print`, in `MomentResolved`, `SceneClosed` and the scene log) is fallible too, so an error inside the loop stops it and is returned. Failed journal commits (external review B3, merged separately) come back through this same `Result` as `EngineError::Commit` / `ControlError::Commit`. On an error the loop returns without committing, so the in-memory world can be part-way through the slice.
    - `StopReason` keeps its four spec variants; no "fault" stop reason or error text inside a `StepReport`.
    - `we-cli` maps these errors to runtime failures (exit 4) with the stable codes `snapshot`, `sim`, `store` or the scene code; `we serve` replies with the same codes. A controller call (`submit`, `defer`, `wait`) carries the typed `EngineError` in `ControlError::Engine`, so it reports the same code, not a generic "engine".
    - The spec sketch in w1 4.1 (`fingerprint`, `save_point`) is updated to match.
    Tests read fingerprints through `tests/common::fingerprint_of`, which fails on an error or on the zero hash, so no determinism compare or golden passes on a world without a fingerprint.

## Decisions 2026-12-21 (integration v3 round 1, chunk r1-act-facts-fields)

21. **A mishap of a cutting or burning tool on a living patient wounds the patient (spec-acts ACTS-2; deviates from s11 3.9 "who=actor").** s11 3.9 gives every mishap wound (degree <= -3 on a primitive with a risk) to the actor. we-acts now decides the body per risk:
    - A **cut** or **burn** risk of a **matter** primitive (cut, heat, ignite, extinguish, assemble, dismantle) is done by the tool or the heat to the thing worked on. When the step's patient is a person or a beast other than the actor, the wound lands on that patient, site `body`.
    - Every other mishap stays the actor's own: strain (carry, exert force, break, dig), fall, a blow (strike, control a creature), choking, and any cut or burn whose patient is a thing, a substance or the actor himself (Myself).
    - `ActEffect::Wound` gains `by` (the actor whose act caused it); `who` is the wounded body. `ActEvent::WoundInflicted` gains `victim`; its `actor` is the acting actor. A hand wound is lowered onto the actor's working arm only when `who == by`.
    Marked `[NEW]` in we-acts `outcome.rs` (`living_patient`). A family that wants a different victim rule overrides it in `outcome_extra`.
