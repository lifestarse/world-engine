# Requests from we-cli (wave 7)

Upstream API changes that would let the CLI drop a local work-around. None blocks the crate.

1. **we-world: a sky query for the god view.** `GodView::sky_at(lat, lon, at) -> Option<SkySample>`
   with the sun's altitude/azimuth, the light state (day / twilight / night) and the outdoor lux
   under the weather's cloud (what `we_sim::sky::sun_elevation` / `lux_at` compute). `we-cli` may
   depend only on core, contracts and world (ARCHITECTURE.md 4). Work-around in pass 2:
   `crates/we-cli/src/sky.rs` copies the closed-form sun of `we_sky::sky::sun_at` and the
   `lux_at` light of we-sim, reading the plain numbers of `oracles().model.sky`; a unit test
   checks it bit-for-bit against both crates (dev-dependencies only). The copy can drift if
   we-sky changes, and it has no moons or eclipses (reported as the gap `cli.sky.moons`), so a
   real facade query is still wanted.

2. **we-world: a read-only open.** `Engine::open` appends a `Resumed` row and commits, so it
   cannot run on `DirStore::open_read_only`. `we inspect`, `we config --dir`, `we verify --replay`
   and the `--dry-run` modes copy the save into a `MemStore` first (`we_cli::store::fork`),
   which costs a full read of the log. An `Engine::open_read_only(store)` (no row appended,
   every write refused) would avoid the copy.

3. **we-world: the genesis spec of an engine.** `Engine::spec() -> &GenesisSpec` (the field is
   `pub(crate)`). Work-around in pass 2: `we verify` reads the `spec` field of the current
   snapshot JSON (`we_cli::store::saved_spec`), which depends on the private snapshot layout.

4. **we-world: serde for `StepReport`, `Embodiable` and `SiteGraph`.** The CLI writes them by
   hand; derived `Serialize` would keep the wire form in one place.

## Review round requests (we-world)
- Engine::advance should defer waiting external controllers itself (ARCHITECTURE 9.3/9.4); we-cli does it in the envelope for now.
- Engine::open should check Versions.data and the genesis-defining config keys against the saved world; we-cli checks both in verify/run.
- Expose the life stage (or adult_y/old_y) per species in Candidate so age_band need not be human-only.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 3 - `Engine::spec()` exists.
- PARTLY: item 4 - `StepReport` and `Embodiable` derive serde, `SiteGraph` derives `Serialize`; the CLI still writes them by hand (its workaround was not removed).
- OPEN: items 1-2 (`GodView::sky_at`, a read-only open) and the review-round requests (advance deferring controllers itself - several we-world tests rely on `advance` stopping at NeedDecision -, version checks in `Engine::open`, life stage per species in `Candidate`).
- NOTE: `we new` takes `--out <dir>` and `we observe` takes the person as a second positional argument now (both forms work).

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `GodView::sky_at(lat, lon, at) -> SkySample` (sun, moons, cloud, lux, lux_sky); `crates/we-cli/src/sky.rs` was deleted and `inspect sky` uses it.
- RESOLVED: item 2 - `Engine::open_read_only` / `DirStore::open_read_only` (no Resumed row, commit refused); `inspect`, `verify --replay` and `rollback` without `--to` use it.
- RESOLVED: item 4 - the CLI writes `StepReport` through serde (`report_json = val(r)`).
- RESOLVED: review items - `advance` now defers waiting controllers itself (`run_until_decision` keeps the old behaviour); `Engine::open` checks the data hash and refuses a config override that changes world keys (`LoadError::WorldKeys`).
- OPEN: life stage per species in `Candidate`.

## Integration round 3 status (2026-12-20)

- RESOLVED: life stage per species - `Embodiable.life_stage` and `GodView::life_stage`; `candidates`, `inspect people` and `inspect person` report it as `age_band` (human template: the old 12 / 18 / 55 bands).
- NEW: `we run --live` advances in slices of `skip_threshold_days`, so a long run lives every day instead of folding into a long skip.

## Changes inside we-cli's own manifest

- `we-links` added to `[dev-dependencies]` of `crates/we-cli/Cargo.toml` (an existing workspace dependency), only for
  the tests: the test fixture `observe::fixture` in `src/observe.rs` builds a `LinkRegistry` with a link that rejects a
  scene; the tests of `src/commands.rs`, `src/observe.rs` and `src/serve.rs` use it to check that `run`, `observe` and
  `serve` report the `SceneFailure`, and `src/error.rs` builds an `ActorError`. The shipped crate
  still depends only on core, contracts and world (ARCHITECTURE.md 4).
