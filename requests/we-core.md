# Requests from we-core

## 1. Pin libm exactly in the workspace (root Cargo.toml)

`[workspace.dependencies] libm = "0.2"` resolves to whatever patch release is newest, and libm patch releases
are not bit-stable. Every transcendental feeds fingerprints, generated planets and save replays.

Requested change:

    libm = "=0.2.16"

Until then we-core pins it locally (`crates/we-core/Cargo.toml`: `libm = "=0.2.16"`), which makes cargo warn
"unused workspace dependency libm". Once the workspace pin lands, we-core can go back to
`libm = { workspace = true }`. A libm bump is a save-format change: update `we_core::math::LIBM_VERSION`, the
bit table in `math::tests::libm_wrappers_table`, and bump `FORMAT_VERSION`. Any other crate that calls libm
directly must use the same pin (better: go through `we_core::math`).

## 2. Declare the MSRV for the workspace

we-core declares `rust-version = "1.89"` (`std::fs::File::try_lock`). Suggest
`[workspace.package] rust-version = "1.89"` and `rust-version.workspace = true` in every crate.
(`crates/README.md` still says edition 2024 while the workspace uses 2021.)

## 3. Notes for downstream crates (no action needed in we-core)

* Pipelines: build the system list as `const PIPELINE: &[SystemEntry<S, SystemError>] = &[sched::shared_entry::<S, MySystem>(), ...]`;
  systems are zero-sized `#[derive(Default)]` structs. Check with `sched::check_pipeline`.
* 128-bit values (we-cosmos positions) must be `canon::Wide` / `canon::UWide` in state and payloads; a bare
  `i128` is refused by canonical JSON.
* Every crate should export `KIND_AUDIENCES: &[(&str, Audience)]` next to `DOMAINS`; we-world's workspace test
  should call `event::check_kinds` and `rng::assert_unique_domains` over all of them.
* Promotable generated entities (residents, items, settlements) must derive their ids with
  `ledger::ledger_formula_id` / `person_formula_id` / `item_formula_id` / `place_formula_id`.
* Observation builders filter with `Event::is_diagnostic()` (or `EventBuf::observable()`).

## Integration round 1 status (2026-12-20)

- RESOLVED: item 1 - the root Cargo.toml pins `libm = "=0.2.16"` and we-core takes it from the workspace (`libm = { workspace = true }`).
- RESOLVED: item 2 - `rust-version = "1.89"` in `[workspace.package]`, inherited by every crate manifest (`rust-version.workspace = true`).
- OPEN: item 3 notes (uniform `KIND_AUDIENCES`/`DOMAINS` in every crate, formula ids for promotable entities) are not enforced workspace-wide yet.

## Integration round 2 status (2026-12-20)

- RESOLVED: workspace constants (requests/we-world.md 9) - every crate root now exports `DOMAINS: &[Domain]` and `KIND_AUDIENCES`; `tests/workspace.rs` checks all 22 crates.
- NOTE: new math: asinh, acosh, atanh, floor, ceil, trunc, round; ActorId is a canonical map key.

## Integration round 3 status (2026-12-20)

- RESOLVED: `id::WoundId` (tag "wd") is the one wound id of the workspace (we-body 6, we-sim 22).
