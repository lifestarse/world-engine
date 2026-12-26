# Requests from we-checks

No change is blocking: the crate builds and its tests pass against we-core as it is.

## 1. Id tags owned by we-checks (workspace-wide uniqueness)

we-checks declares, with `we_core::define_id!`:

| Id | Tag | Meaning |
|---|---|---|
| `TopicId` | `tp` | knowledge topic in an actor's memory |
| `GroundId` | `gr` | a ground in a persuasion |
| `DiseaseId` | `dz` | a disease (body immunity, disease saves) |
| `WoundId` | `wd` | a wound (derived from its attack: `WoundId::of_attack`) |
| `AttackId` | `at` | one resolved attack |

we-body, we-fight and everyone above should **reuse** these, not declare their own `WoundId` /
`DiseaseId`. we-core has no registry of id tags; a workspace test (in we-world, next to the
`DOMAINS` check) that collects every `RawId::TAG` and checks uniqueness would catch clashes.

## 2. Key tags in the `rng::tag::USER..` range

we-checks uses `USER + 0` (`DiceScope`), `USER + 1` (`RollKey` as a key part), `USER + 2`
(`SaveKind`). Suggest a short table of USER tags per crate in ARCHITECTURE.md 6.1 so two crates never
give the same tag to different types that can meet in one key.

## 3. `Degree`'s derived `Ord` (we-core, informational)

`we_core::scale::Degree` derives `Ord` from declaration order, so `Critical < Great < ... < Impossible`
— the reverse of `value()`. we-checks compares degrees only through `value()`. Either document this on
the type or implement `Ord` by `value()` before other crates start sorting by degree.

## 4. Notes for downstream crates

* Entry point: `we_checks::Judge` (skill registry + `Rules`). `Rules::default()` is the improved engine
  (pain, fatigue, fixes of p6 7.1/7.2/7.7/7.14); `Rules::python_parity()` switches them off.
* Dice: `DiceSource::new(seed, DiceScope::…)`, one stream per subsystem; keys are `RollKey::new(parts)` /
  `key.sub(parts)`, never hashed strings. `act_key(n, Role)` replaces the Python `key_of`.
* Reference body tables, capacities, `WOUND_FACTOR`, `SHOCK_FACTOR`, bleeding/clotting tables, cold kernel
  and anthropometry (s09 3.0, ARCHITECTURE.md C3) are in `body_ref`, `actor`, `combat`, `cold`.
* Sky light (p6 3.17) is not here (we-sky). `resolve::light_modifier` / `resolve::is_day` are the d100 side.
* Provenance (p6 8.1): `AttackRecord` / `DamageRecord` have private fields and **no `Deserialize`** — only
  `Judge::attack` / `Judge::resolve_damage` make them (compile_fail doc tests). The engine keeps attacks in a
  `combat::AttackLedger` (`Judge::attack_logged` -> `AttackId`, `Judge::resolve_damage_by_id`); the ledger is
  (de)serializable as engine state only and its loader refuses records whose digest or id does not match.
  The digest is a corruption / replay-audit check, not a MAC: never load a ledger handed over by a controller.
  we-fight / we-world should store the `AttackLedger` in engine state and pass `AttackId`s to controllers.
* Bridge (p6 3.18): `actor::sheet(id, age, skills, conditions)`.
* Event payloads from before/after states: `events::{ActorDiff::between, condition_changes, vital_change,
  wounds_inflicted, attitude_change}`.
* Fatigue (p6 8.7) acts only through the motor modifier gated by `Rules::fatigue`; `capacities()` no longer
  scales strength/speed/endurance by fatigue (`FATIGUE_CAP_LOSS` was removed).
* Exposure-integrated saves (p6 8.12): `saves::PoisonExposure` + `Judge::save_poison_exposure` (peak body
  load), `Judge::disease_course` (daily rolls keyed by (actor, disease, day)).
* Event payloads: `we_checks::events` (`checks.*` kinds), listed in `we_checks::KIND_AUDIENCES`; RNG domains in
  `we_checks::DOMAINS`.

## Integration round 1 status (2026-12-20)

- OPEN: nothing in this file was implemented upstream in this round; every local workaround named above is still in place and still needed.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 3 - Degree Ord equals value order (documented in we-core and tested); `degree_of` never returns Impossible (tested).
- NOTE: new `AttackOpts.defense_disadvantage` (defaults to 0, skipped in JSON when 0, so old records keep their bytes).

## Integration round 3 status (2026-12-20)

- RESOLVED (we-body 6, we-sim 22): `WoundId` is now `we_core::id::WoundId` re-exported; `of_attack`, `striker_of_attack` and `derived` moved to the `WoundIds` trait (same derivation, same ids).

## Integration round 4 status (2026-12-20, we-checks fixer)

- PARTIAL: item 1 - `we_checks::RAW_ID_TAGS` (`tp`, `gr`, `dz`, `at`; `WoundId` is we-core's) is exported next to `DOMAINS`
  (unit test `tag_tests::raw_id_tags_are_unique_and_match_the_ids`). Named `RAW_ID_TAGS`, not `ID_TAGS`, because
  `we_contracts::control::ID_TAGS` already means something else. OPEN for we-world: the workspace test
  `raw_id_tags_are_unique_across_crates` in crates/we-world/tests/workspace.rs, which needs a `RAW_ID_TAGS` from every crate
  that calls `define_id!` (we-core, we-contracts, we-perception, ...).
- PARTIAL: item 2 - `we_checks::USER_KEY_TAGS` lists (offset, KeyPart type, encoding after the tag). Test
  `tag_tests::user_key_tag_encodings_match_the_table` pins the encodings. OPEN: the per-crate table in ARCHITECTURE.md 6.1.
  The USER tags that overlap today, and why none of them collide:
  | offset | we-checks | other crate | encoding after the tag | verdict |
  |---|---|---|---|---|
  | +0 | `DiceScope`: uint, uint | we-contracts enum/key types: str(type name), ... | UINT (0x01) vs STR (0x07) as the next byte | never equal bytes |
  | +0 | `DiceScope`: uint, uint | we-names `Phoneme`: uint | same first bytes | no crate puts a we-names part into a we-checks key (we-names does not depend on we-checks; we-society passes `LanguageId` only to `NameService`) |
  | +1 | `RollKey`: 16 raw bytes | we-names `LanguageId`: uint, uint, uint | different | same as above |
  | +2 | `SaveKind`: uint | we-names `FamilyId`: uint, uint | different | same as above |
  The keys never meet today, so nothing needs to move. Moving we-checks tags would change every dice stream and every
  golden, so if a range has to move, it should be we-names (for example to `USER + 0x20..`).
- OPEN for we-fight / we-world: item 4, provenance. Nothing outside we-checks uses `AttackLedger`, `attack_logged` or
  `resolve_damage_by_id`. we-fight `KernelPorts::strike` still calls `Judge::attack` / `Judge::resolve_damage` and drops the
  record. we-checks already has the whole API, so this needs no change here.
- NEW (we-body request 4): `actor::WoundCare { healed, tourniquet }` lives in `Actor::wound_care` (a map keyed by wound id, so
  `Wound` literals downstream still compile; skipped in JSON when empty, so existing sheets keep their bytes).
  `capacities` reads it through `actor::part_factors_of` (per wound `WF + (1 - WF) * healed`; a limb under a tourniquet is 0,
  the same rule as `we_body::injury::part_factors`). `combat::stand_up` (working leg) uses it too, and
  `combat::advance_bleeding` loses no blood from a limb wound under a tourniquet. `validate` refuses an entry with no
  matching wound, or `healed` outside 0..=1. we-body can now fill `wound_care` in `actor_sheet` and stop baking healing and
  tourniquets into the body. `caps::bake` is still needed for state, old wounds and shock.

## Integration v3 round 1 status (2026-12-21, chunk r1-fight-records)

Merged into main in 2220bec (2026-12-25): round 4 item 4, provenance (REQ-CHECKS-4-LEDGER) is RESOLVED;
`wecargo test --workspace --no-fail-fast` on the merged tree: 3493 passed, 0 failed, 3 ignored, goldens included.
What is marked OPEN below stays open.

- RESOLVED: item 4, provenance (REQ-CHECKS-4-LEDGER). we-fight `KernelPorts::strike_wound` now calls `attack_logged`
  and `resolve_damage_by_id`. The records go from the ports to `Scene.attacks` (we-links `run_moment`), and then into
  `WorldState.attacks` after every resolved scene moment and when the scene closes (we-world `Engine::keep_attacks`), so a
  moment that fails after its fight keeps the records of its blows. A clash under one id is a gap
  (`fight.attack_ledger` / `world.scene.attack_ledger`), never dropped silently. Its subject names the scene key, the blow (attack id,
  attacker, defender) and the digest of the refused record, so each refused record has its own row. The world ledger is saved with the
  state (skipped while empty, so worlds without a fight keep their bytes). Tests: we-fight
  `kernel_strike_logs_every_attack`, we-links `fight_moments_log_their_attacks` and
  `every_attack_record_the_scene_refuses_is_a_gap_that_names_its_blow`, we-world `every_refused_attack_record_is_a_gap_that_names_its_blow`,
  `the_attack_ledger_is_kept_and_reopens` (replay and snapshot reopen give the same records and fingerprint) and
  `a_moment_that_fails_after_its_fight_keeps_the_records_of_its_blows` (crates/we-world/src/scene.rs).
  `Engine::close_scene` takes the records before it applies the scene's queued effects, so the wounds and the records of a
  failed moment reach the world together. The ledger is one of the reasons for we-world `SNAPSHOT_FORMAT` 11 (DECISIONS.md 42):
  a format-10 save would open with an empty ledger although fights came before it, so it is refused as a version mismatch.
  Open: a repeated `SceneSpec.key` repeats the dice and the `AttackId`s, because `open_scene` does not refuse it. A second
  fight of the same people under it then ends in the gap `world.scene.attack_ledger` where its records differ
  (DECISIONS.md 42). A wound whose id the sheet still holds from the first fight is not added and is told as the gap `fight.wound_id`
  (we-fight `strike`, test `a_wound_under_an_id_the_sheet_already_holds_is_a_gap`). Refusing a used key would be an owner decision.
  Open: the ledger grows by one record per blow and is never pruned. A retention rule (for example dropping records
  of closed scenes once their damage is in the log) would be an owner decision.
