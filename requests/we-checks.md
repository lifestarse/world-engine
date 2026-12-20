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
