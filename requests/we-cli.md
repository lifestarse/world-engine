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

- RESOLVED: item 1 - `GodView::sky_at(lat, lon, at) -> SkySample` (sun, moons, cloud, lux; `lux_sky` was dropped later, when `lux` became the light of the full sky model under cloud and fog); `crates/we-cli/src/sky.rs` was deleted and `inspect sky` uses it.
- RESOLVED: item 2 - `Engine::open_read_only` / `DirStore::open_read_only` (no Resumed row, commit refused); `inspect`, `verify --replay` and `rollback` without `--to` use it.
- RESOLVED: item 4 - the CLI writes `StepReport` through serde (`report_json = val(r)`).
- RESOLVED: review items - `advance` now defers waiting controllers itself (`run_until_decision` keeps the old behaviour); `Engine::open` checks the data hash and refuses a config override that changes world keys (`LoadError::WorldKeys`).
- OPEN: life stage per species in `Candidate`.

## Integration round 3 status (2026-12-20)

- OPEN (was RESOLVED; reopened by chunk r1-species-profile, DECISIONS.md 41): life stage per species. Blocked on requests/we-sim.md item 41. The fields exist (`Embodiable.life_stage`, `GodView::life_stage`; `candidates`, `inspect people` and `inspect person` report them as `age_band`), but they use the human 12 / 18 / 55 bands for every species, because the person model gives everybody human ages. The species' own timing comes with item 41.
- NEW: `we run --live` advances in slices of `skip_threshold_days`, so a long run lives every day instead of folding into a long skip.

## Changes inside we-cli's own manifest

- `we-links` added to `[dev-dependencies]` of `crates/we-cli/Cargo.toml` (an existing workspace dependency), only for
  the tests: the test fixture `observe::fixture` in `src/observe.rs` builds a `LinkRegistry` with a link that rejects a
  scene; the tests of `src/commands.rs`, `src/observe.rs` and `src/serve.rs` use it to check that `run`, `observe` and
  `serve` report the `SceneFailure`, and `src/error.rs` builds an `ActorError`. The shipped crate
  still depends only on core, contracts and world (ARCHITECTURE.md 4).

## Integration v3, coordinator round 1 status (2026-12-24, chunk r1-names)

- RESOLVED: names generator check (s05 8.10, requests/we-names.md 2) - a save of another names generator (`LoadError::NamesGenerator`) exits 3 with the error code `names_generator` from every command that opens the world; `we verify` also exits 3 and lists `names_generator` in `problems`. Test: `a_save_of_another_names_generator_exits_with_the_version_code`.
- CHANGED: a save of another `SNAPSHOT_FORMAT` whose manifest names this build is now `LoadError::VersionMismatch`: exit 3 with the error code `version_mismatch` from every command that opens the world (before: `LoadError::Snapshot`, code `snapshot`, exit 2); `we verify` lists `version_mismatch` in `problems`, with and without `--replay`. Test: `a_save_of_another_snapshot_format_exits_with_the_version_code`.
- CHANGED: `we verify --replay` no longer lists `replay` when the open is refused for a version mismatch. Before, a replay refused by the open alone (manifest matching this build) was the problem `replay`, exit 2; a manifest mismatch (`version` / `data`) already exited 3 but listed `replay` as well. Any other refused replay is still `replay`, exit 2 when the manifest matches. Test: `verify_separates_manifest_data_and_version_problems`.
- CHANGED: `we verify` checks the snapshot format and the names generator with and without `--replay` (problems `version_mismatch` / `names_generator`, exit 3; JSON `versions.snapshot_format` and `versions.names_generator`). Unit tests in crates/we-cli/src/commands.rs: `verify_reports_another_snapshot_format_with_and_without_replay`, `verify_reports_another_names_generator_with_and_without_replay`, `a_replay_of_an_undecodable_snapshot_fails_verification`, `a_snapshot_without_a_format_number_fails_verification`, `a_tampered_snapshot_is_not_a_version_mismatch`.
- CHANGED: a manifest.json that names this build but disagrees with the manifest row of the log is `manifest_mismatch`, exit 2, from `we verify` (`--replay` adds `replay`) and from every command that opens the world or reads its saved configuration: `inspect`, `run`, `serve`, `observe`, `rollback`, `config --dir` (before: `version_mismatch`, exit 3, with this build's own versions in the detail). The decision is made once, in `From<StoreError> for CliError` (src/error.rs). Tests: `a_manifest_that_disagrees_with_the_log_fails_verification`, `a_manifest_of_this_build_that_disagrees_with_the_log_is_damage`.
- CHANGED: `we verify` reports the problem `empty`, exit 2, for a save without a snapshot. Test: `a_save_without_a_snapshot_fails_verification`.
- CHANGED: `match` fields of the `we verify` report that were not compared are null, and the new field `snapshot_errors` has the texts of snapshot fields that do not decode; world.json is no longer blamed for a snapshot that is damaged or does not decode. Tests: `an_undecodable_snapshot_spec_does_not_blame_the_world_file`, `a_snapshot_without_a_names_generator_hash_fails_verification`, `a_tampered_snapshot_is_not_a_version_mismatch`.
- CHANGED: a failed close in `we new`, `we run`, `we rollback --to`, `we observe` and `we serve` (end of input, `close`, `quit`) keeps the engine's code instead of `store`. Tests: `a_failed_close_keeps_the_engine_error`, `a_failed_close_at_the_end_of_the_input_keeps_the_engine_error` (src/serve.rs).
- CHANGED: save points that cannot be listed are an error, not an empty list: `inspect world` and the protocol answer `store`, `we verify` has the text in `record.save_points.error`. `DirStore::kept_seqs` now reports an unreadable `kept` directory. Tests: `unreadable_save_points_are_a_store_error_not_an_empty_list` (inspect.rs, serve.rs), `unreadable_save_points_fail_verification_with_the_error`, we-core `an_unreadable_kept_directory_is_an_error`.
- CHANGED: `we inspect` exits 4 for the codes `store` and `snapshot` (before: 1, a usage error); `not_found` stays 1.
- CHANGED: a commit interrupted before the rename of its snapshot no longer makes a read-only open `corrupt`: `DirStore::current_snapshot` reads the committed `snapshot.json.pending`. `we run --save-every` / `--config` reads the saved configuration under the writer lock. Tests: we-core `a_read_only_open_reads_a_committed_snapshot_that_was_not_renamed`, `the_config_of_an_interrupted_commit_is_the_committed_one` (we-cli src/store.rs), `a_run_with_a_changed_config_repairs_an_interrupted_commit`.
- OPEN: no test shows that `quit` answers `snapshot` for a world that does not serialize. we-cli cannot make such a world (the engine state is private to we-world). Needed: a test hook in we-world. Owner: we-world with we-cli.
- CHANGED: `we run --save-every` / `--config` and `we config --dir` refuse a save of another build with `version_mismatch`, exit 3, before they decode its configuration. Test: `the_saved_config_of_another_snapshot_format_exits_with_the_version_code`.
- CHANGED: a refused `rollback` to a save point of another build is `version_mismatch` / `names_generator`, exit 3 on the command line and the same codes in the serve protocol (before: `snapshot`, exit 2, and `rollback`). Tests: `rollback_errors_keep_version_and_verification_apart`, `rollback_protocol_codes_name_a_save_point_of_another_build`.
- CHANGED: `we verify` does not read the format number and the names hash of a snapshot in a save whose manifest.json disagrees with the log: the save is `manifest_mismatch`, exit 2, whatever they show. Test: `a_manifest_that_disagrees_with_the_log_fails_verification`.
- CHANGED: a `rollback` over the serve protocol forgets the controllers that were waiting on the abandoned line, also when only the commit after the rewind failed; a refused one keeps them. Tests: `a_rollback_forgets_who_was_waiting_on_the_abandoned_line`, `a_rollback_whose_last_commit_fails_forgets_the_abandoned_line_too`, `a_refused_rollback_keeps_who_was_waiting` (src/serve.rs).
- CHANGED: `we verify` does not decode the snapshot of a save another build wrote: an intact one reports only `version` or `data` (exit 3), without `snapshot`, `version_mismatch` or `names_generator` next to it. Test: `an_intact_save_of_another_build_is_not_reported_as_damaged`.
- CHANGED: `we run` checks the span before it opens the save, so a run refused with code `span` for its arguments no longer stores the configuration of `--config` / `--save-every`. Test: `a_run_with_a_bad_span_keeps_the_saved_config`.
- RESOLVED (28 Dec 2026, fix/r11-links; not built yet): a span that ends beyond the clock range, one over 10 000 years and an instant before the clock are measured from the last committed instant and refused before the configuration is stored. Tests: `a_refused_target_keeps_the_saved_config`, `the_target_is_measured_from_the_last_committed_instant`, `an_advance_to_the_past_is_refused`.
- CHANGED: `we config --dir` beside a live writer no longer reports a sound save as `corrupt` when a snapshot is committed between indexing the log and reading snapshot.json. The read is repeated when the last snapshot mark moved (at most 8 reads, then the new runtime code `busy`, exit 4); a mismatch under an unchanged mark stays `corrupt`, exit 2. Tests (src/store.rs): `a_snapshot_committed_during_the_read_is_not_corrupt`, `a_snapshot_replaced_during_every_read_is_busy`, `a_tampered_snapshot_is_corrupt_while_a_writer_adds_rows`.
- RESOLVED (28 Dec 2026, fix/r11-links; not built yet): `serve` / `observe --dry-run` (`fork`), `inspect`, `verify` and `rollback` without `--to` read one moment of a save beside a live writer, else `busy`, exit 4. Tests: `a_copy_made_beside_a_writer_is_of_one_moment`, `a_copy_torn_at_every_read_is_busy`, `verify_beside_a_writer_finds_no_damage`, we-core `a_commit_during_a_read_only_check_is_no_damage`.
- CHANGED: over the serve protocol a `subscribe` during an active subscription only replaces its `kinds`; it no longer skips the rows an `event_error` named. Test: `a_subscribe_during_a_subscription_keeps_the_undelivered_rows_due` (src/serve.rs).
- NEW tests of a rollback to a save point of another build through the command and the protocol: `a_rollback_to_a_save_point_of_another_build_exits_with_the_version_code`, `rollback_over_the_protocol_names_a_save_point_of_another_build` (src/serve.rs).
- NOTE: the tests named without a file are in crates/we-cli/tests/e2e.rs, src/commands.rs or src/error.rs. They pass in the workspace run of merge 0b40d43 (4020 passed, 0 failed, 3 ignored).

## Round 2, team saves (2026-12-26)

- RESOLVED (merge 12f998f; far-skip-rollup#25): `anchor_lag` had no reader. A run whose head anchor could not be written said nothing, and `we verify` always printed null, because a read-only store never set the field. Now the final object of `new`, `run`, `observe` and `rollback --to` and the serve responses to `info`, `close` and `quit` have `anchor_lag` (null: nothing is behind), and `DirStore::open_read_only` reads it from the files. Tests: `an_anchor_that_cannot_be_written_is_in_the_result_and_in_verify` (src/commands.rs), `the_final_result_names_an_anchor_that_could_not_be_written` (src/observe.rs), `an_anchor_that_could_not_be_written_is_named_until_it_catches_up` (src/serve.rs), we-core `a_read_only_open_reads_the_lag_from_the_files`. A serve session that ends with its input has no response after its last commit; `we verify` shows that lag.
- RESOLVED (merge 12f998f; space-place-graph#28): a store that fails while a save is opened is the error of the store (a full disk: code `io`, exit 4), no longer `replay`, exit 2. Tests: we-world `a_store_failure_while_opening_is_not_a_failed_replay` (persist.rs), `a_store_that_fails_during_the_open_is_a_runtime_failure` (src/store.rs).
- NOTE: these tests pass in the workspace run of merge 12f998f (4103 passed, 0 failed, 3 ignored).

## Round 2, team daily (merge 12f998f)

- RESOLVED (far-skip-rollup#1; DECISIONS.md 66): a run of more than `MAX_RUN_YEARS` (10 000 years) is refused before the world changes: exit 1,
  code `span_too_long`. Tests: `a_run_longer_than_one_run_may_be_is_a_usage_error` (tests/e2e.rs),
  `a_span_that_is_too_long_is_a_usage_error` (src/error.rs), we-world `a_run_longer_than_the_limit_is_refused_and_changes_nothing`.
- RESOLVED (28 Dec 2026, fix/r11-links; not built yet): it is refused before the configuration is stored, like a span beyond the clock range (see above).
