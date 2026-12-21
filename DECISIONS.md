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

## Decisions 2026-12-21 (integration v3 coordinator round 1, chunk r1-docs-decisions; owner to confirm)

(Number 21 is left to the sheltered-day decision of chunk r1-sheltered-day-decision, made in the same round.)

22. **Space owner keys keep the s09 [NEW] defaults; s01 3.19 "unset" applies only where an owner decision says "no value" (spec-society:CON-1).** s01 3.19 sketches `layout`, `places`, `transport`, `residents` as "all Option: unset => the mechanic reports a gap", while s09 2.10 (the spec that owns these keys) turns the Python `space.OWNER` registry into a `SpaceConfig` with [NEW] defaults, because with every value unset the Python stair climb, flat counts and household sizes were None everywhere in practice (s09 7, defects 3 and 14). s09 wins, under decision 11 (improved behaviour is the default):
    - `space.layout`: town 5 storeys, big city 9; `space.residents`: 4 flats per storey, 2.5 people per flat (mean); `space.places`: hiding spots and cover of the s09 8.4 table (field and forest absent: they come from the canopy, s09 3.1.9), opening hours station 5-24 h, market 6-14 h, clinic 8-18 h; `space.transport` as s09 2.10.
    - These are proposals (provenance `Proposed`), overridable per world. A world that sets a key to None (or an empty map) makes it pending in `WorldConfig::pending()` and the mechanic reports a gap, as s01 3.19 rule 2 describes.
    - `env.mud_rain_mm` is different: s01 3.9 records an explicit owner decision "no value" (it needs soil texture), so it stays None by default and the s09 2.10 "5 mm" is only a proposal a world may set.
    - The s01 3.19 sketch is corrected to match (`space: SpaceConfig` with s09 defaults). Test: we-contracts `config::tests::space_defaults_follow_s09`.
23. **The `pairs` / `opt_pairs` adapters stay the wire form of every ActorId-keyed (and TargetRef- or tuple-keyed) contract map (requests/we-contracts.md item 1 follow-up).** `ActorId` is a `we_core::canon` KEY_MARKER key, but only `we_core::canon` understands that text form: plain `serde_json` (used by `parse`, `from_value`, the knowledge dump and other read paths) rejects a non-string map key, and TargetRef keys are not KEY_MARKER types at all. Such maps are therefore written as a sorted list of `[key, value]` pairs, duplicate keys rejected on read. Dropping the adapters would need every read and write of these records to go through canon and a snapshot format bump; not worth it in v1. Test: we-contracts `validate::pairs_tests::pairs_stay_the_wire_form` (asserts that plain serde_json cannot write the map, the pairs form, canon agreement and duplicate rejection).
