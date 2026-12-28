//! Tests of commands, mainly run, verify and rollback, on sound, damaged and foreign saves, and of the errors they report.

use super::*;
use crate::error::{EXIT_RUNTIME, EXIT_USAGE};
use crate::observe::fixture::engine_with_a_failing_scene;
use std::path::PathBuf;
use we_core::canon;
use we_core::record::{MemStore, Shared, SnapshotWrite};
use we_links::Point;

#[test]
fn the_final_result_of_a_run_lists_the_scenes_a_link_error_stopped() {
    let (mut e, want, _) = engine_with_a_failing_scene(MemStore::new(), Point::BeforeInputs);
    // Many calls, and the progress lines are thrown away as `--quiet` does: the failure of an
    // early call is still in the final object.
    let target = e.now().checked_add(Span::minutes(20)).unwrap();
    let v = run_to(&mut e, target, false, Some(Span::minutes(1)), |_| Ok(())).unwrap();
    assert!(v["calls"].as_u64().unwrap() > 2, "{v}");
    assert_eq!(v["failed"], json!([val(&want)]), "{v}");
    // A later run lists only its own failures; the key is there when there are none.
    let target = e.now().checked_add(Span::minutes(5)).unwrap();
    let v = run_to(&mut e, target, false, None, |_| Ok(())).unwrap();
    assert_eq!(v["failed"], json!([]), "{v}");
}

/// The last deferral of a run resolves the moment and stops the scene; no report follows it.
#[test]
fn a_scene_stopped_by_the_last_deferral_is_in_the_result() {
    let (mut e, want, people) = engine_with_a_failing_scene(MemStore::new(), Point::Resolve);
    let c = e
        .attach(people[0], we_world::ControlMode::External)
        .unwrap();
    let r = e.run_until_decision(Span::minutes(1)).unwrap();
    assert_eq!(r.stopped, StopReason::NeedDecision);
    e.defer(c).unwrap();
    // The run starts at its end: it makes no call that could report the failure.
    let target = e.now();
    let v = run_to(&mut e, target, false, None, |_| Ok(())).unwrap();
    assert_eq!(
        (v["calls"].as_u64(), &v["failed"]),
        (Some(0), &json!([val(&want)])),
        "{v}"
    );
}

/// Runs 20 minutes in which a link error stops a scene and the run itself fails too: the
/// error, whose detail has to end with the stopped scene.
fn failed_run(
    slice: Option<Span>,
    store: &Shared<MemStore>,
    progress: impl FnMut(&Value) -> Result<(), CliError>,
    before: impl FnOnce(),
) -> CliError {
    let (mut e, want, _) = engine_with_a_failing_scene(store.clone(), Point::Resolve);
    let target = e.now().checked_add(Span::minutes(20)).unwrap();
    before();
    let err = run_to(&mut e, target, false, slice, progress).unwrap_err();
    let named = format!("; scenes stopped by a link error: {}", json!([val(&want)]));
    assert!(err.detail.ends_with(&named), "{err}");
    err
}

#[test]
fn a_failed_run_names_the_scenes_stopped_before_it() {
    let new_store = || Shared::new(MemStore::new());
    let break_store = |s: &Shared<MemStore>| s.0.borrow_mut().fail_next_appends(1);
    // The close fails after the only call, whose progress line `--quiet` threw away.
    let store = new_store();
    let err = failed_run(
        None,
        &store,
        |_| {
            break_store(&store);
            Ok(())
        },
        || (),
    );
    assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "io"), "{err}");
    assert!(err.detail.contains("injected append failure"), "{err}");
    // The progress line that carries the failure cannot be written.
    let store = new_store();
    let closed = |_: &Value| Err(CliError::runtime("io", "output closed"));
    let err = failed_run(None, &store, closed, || ());
    assert!(err.detail.starts_with("output closed; "), "{err}");
    // The call after the one that reported the failure cannot commit.
    let store = new_store();
    let after_report = |line: &Value| {
        if !line["progress"]["failed"].is_null() {
            break_store(&store);
        }
        Ok(())
    };
    let err = failed_run(Some(Span::minutes(1)), &store, after_report, || ());
    assert_eq!(
        (err.exit, err.code),
        (EXIT_RUNTIME, "commit_failed"),
        "{err}"
    );
    // The call that stops the scene cannot commit, so it returns no report.
    let store = new_store();
    let err = failed_run(None, &store, |_| Ok(()), || break_store(&store));
    assert_eq!(
        (err.exit, err.code),
        (EXIT_RUNTIME, "commit_failed"),
        "{err}"
    );
}

/// A fresh bare save of two people (`we new`).
fn new_save(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("we-cli-cmd-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let out = cmd_new(&NewArgs {
        dir: Some(dir.clone()),
        out: None,
        seed: 78,
        genesis: None,
        config: None,
        data_dir: None,
        bare: true,
        persons: Some(2),
    })
    .unwrap();
    let v = out.value.expect("a result");
    assert_eq!(v.get("anchor_lag"), Some(&Value::Null), "{v}");
    dir
}

/// Commits the current snapshot again, changed by `change`: a valid record commit, so the
/// chain, the snapshot mark and the manifest stay sound.
fn recommit(dir: &Path, change: impl FnOnce(&mut Value)) {
    let mut record = Record::open(DirStore::open(dir).unwrap()).unwrap();
    let bytes = record.load_snapshot().unwrap().expect("a snapshot");
    let mut snap: Value = serde_json::from_slice(&bytes).unwrap();
    change(&mut snap);
    let bytes = canon::to_canon_bytes(&snap).unwrap();
    record
        .commit(Some(SnapshotWrite { bytes, keep: false }))
        .unwrap();
}

/// A save at `dir` whose manifest.json and log both name `versions`, with the snapshot `snap`.
fn save_of_build(dir: &Path, versions: &canon::Versions, snap: &Value) {
    let _ = std::fs::remove_dir_all(dir);
    let mut record = Record::open(DirStore::create(dir, versions).unwrap()).unwrap();
    record.stamp(versions.clone()).unwrap();
    let bytes = canon::to_canon_bytes(snap).unwrap();
    record
        .commit(Some(SnapshotWrite { bytes, keep: false }))
        .unwrap();
}

/// `we run <dir> --minutes <minutes> --quiet [--save-every <rows>]`.
fn run_args(dir: &Path, minutes: i64, save_every: Option<u64>) -> RunArgs {
    RunArgs {
        dir: dir.to_path_buf(),
        span: SpanArgs {
            days: None,
            years: None,
            minutes: Some(minutes),
            until: None,
        },
        save_every,
        quiet: true,
        config: None,
        no_defer: false,
        live: false,
    }
}

fn verify(dir: &Path, replay: bool) -> (i32, Value) {
    let out = cmd_verify(&VerifyArgs {
        dir: dir.to_path_buf(),
        replay,
    })
    .unwrap();
    (out.exit, out.value.expect("a report"))
}

/// Every command that opens the world refuses a save of another snapshot format with exit 3;
/// `verify` says so without `--replay`, and once with it.
#[test]
fn verify_reports_another_snapshot_format_with_and_without_replay() {
    let dir = new_save("format");
    let (exit, v) = verify(&dir, false);
    assert_eq!((exit, &v["problems"]), (EXIT_OK, &json!([])), "{v}");
    assert_eq!(
        v["versions"]["snapshot_format"],
        json!({"save": SNAPSHOT_FORMAT, "engine": SNAPSHOT_FORMAT, "match": true}),
        "{v}"
    );
    recommit(&dir, |snap| snap["format"] = json!(SNAPSHOT_FORMAT - 1));
    for replay in [false, true] {
        let (exit, v) = verify(&dir, replay);
        assert_eq!(exit, EXIT_VERSION, "{v}");
        assert_eq!(v["ok"], false, "{v}");
        assert_eq!(v["problems"], json!(["version_mismatch"]), "{v}");
        assert_eq!(
            v["versions"]["snapshot_format"],
            json!({"save": SNAPSHOT_FORMAT - 1, "engine": SNAPSHOT_FORMAT, "match": false}),
            "{v}"
        );
        // The other fields of that format are not read, so nothing is said about them.
        let names = &v["versions"]["names_generator"];
        assert_eq!(
            (&names["save"], &names["match"]),
            (&Value::Null, &Value::Null),
            "{v}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// s05 8.10: the same for a save of another names generator.
#[test]
fn verify_reports_another_names_generator_with_and_without_replay() {
    let dir = new_save("names");
    let save = "5a".repeat(16);
    recommit(&dir, |snap| snap["names_generator"] = json!(save));
    for replay in [false, true] {
        let (exit, v) = verify(&dir, replay);
        assert_eq!(exit, EXIT_VERSION, "{v}");
        assert_eq!(v["ok"], false, "{v}");
        assert_eq!(v["problems"], json!(["names_generator"]), "{v}");
        let names = &v["versions"]["names_generator"];
        assert_eq!(names["save"], json!(save), "{v}");
        assert_eq!(names["match"], false, "{v}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The manifest.json of this build copied over the save of an older one: the log still names the
/// older build, so the save is damaged (exit 2), and neither `--replay` nor a command that opens
/// the world turns that into a save of another build (exit 3).
#[test]
fn a_manifest_that_disagrees_with_the_log_fails_verification() {
    let current = new_save("manifest-current");
    let older =
        std::env::temp_dir().join(format!("we-cli-cmd-{}-manifest-older", std::process::id()));
    let sound = DirStore::open_read_only(&current)
        .unwrap()
        .current_snapshot()
        .unwrap()
        .expect("a snapshot");
    let versions = canon::Versions {
        engine: "0.0.0".into(),
        ..we_world::engine::versions()
    };
    // Nor does a stamp of the snapshot, which no command reads from a damaged save.
    let stamps = [
        ("the stamps of this build", None),
        (
            "another format",
            Some(("format", json!(SNAPSHOT_FORMAT - 1))),
        ),
        (
            "another names generator",
            Some(("names_generator", json!("5a".repeat(16)))),
        ),
    ];
    for (case, stamp) in stamps {
        let mut snap: Value = serde_json::from_slice(&sound).unwrap();
        if let Some((key, value)) = stamp {
            snap[key] = value;
        }
        save_of_build(&older, &versions, &snap);
        std::fs::copy(current.join("manifest.json"), older.join("manifest.json")).unwrap();

        let (exit, v) = verify(&older, false);
        assert_eq!(exit, EXIT_VERIFY, "{case}: {v}");
        assert_eq!(v["versions"]["match"], true, "{case}: {v}");
        assert_eq!(v["problems"], json!(["manifest_mismatch"]), "{case}: {v}");
        for stamp in ["snapshot_format", "names_generator"] {
            let stamp = &v["versions"][stamp];
            assert_eq!(
                (&stamp["save"], &stamp["match"]),
                (&Value::Null, &Value::Null),
                "{case}: {v}"
            );
        }
        let (exit, v) = verify(&older, true);
        assert_eq!(exit, EXIT_VERIFY, "{case}: {v}");
        assert_eq!(
            v["problems"],
            json!(["manifest_mismatch", "replay"]),
            "{case}: {v}"
        );
        assert_eq!(
            v["replay"]["error"]["code"], "manifest_mismatch",
            "{case}: {v}"
        );

        // The same save, the same answer: a read-only open, a writable one and an in-memory copy.
        let (mut input, mut out) = (std::io::empty(), Vec::<u8>::new());
        let mut io = Io {
            input: &mut input,
            out: &mut out,
            pretty: false,
        };
        let opened = [
            (
                "inspect",
                cmd_inspect(&InspectArgs {
                    dir: older.clone(),
                    what: None,
                }),
            ),
            ("run", cmd_run(&run_args(&older, 1, None), &mut io)),
            (
                "run --save-every",
                cmd_run(&run_args(&older, 1, Some(100)), &mut io),
            ),
            (
                "config --dir",
                cmd_config(&ConfigArgs {
                    pending: false,
                    defaults: false,
                    bare: false,
                    dir: Some(older.clone()),
                    config: None,
                }),
            ),
            (
                "serve --dry-run",
                cmd_serve(
                    &ServeArgs {
                        dir: older.clone(),
                        god: false,
                        dry_run: true,
                    },
                    &mut io,
                ),
            ),
            (
                "rollback",
                cmd_rollback(&RollbackArgs {
                    dir: older.clone(),
                    to: None,
                }),
            ),
        ];
        for (name, result) in opened {
            let e = result.expect_err(name);
            assert_eq!(
                (e.exit, e.code),
                (EXIT_VERIFY, "manifest_mismatch"),
                "{case}, {name}: {e}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&current);
    let _ = std::fs::remove_dir_all(&older);
}

/// An intact save of another build is a version mismatch and nothing else: its snapshot has the
/// keys and the names generator of that build, which are neither decoded nor compared here.
#[test]
fn an_intact_save_of_another_build_is_not_reported_as_damaged() {
    let current = new_save("other-build-source");
    let other = std::env::temp_dir().join(format!("we-cli-cmd-{}-other-build", std::process::id()));
    let mut snap = saved_snapshot(&current).unwrap().expect("a snapshot");
    snap["cfg"]["gone_key"] = json!(1);
    snap["names_generator"] = json!("5a".repeat(16));
    let this = we_world::engine::versions();
    let another_engine = canon::Versions {
        engine: "another-engine".into(),
        ..this.clone()
    };
    let another_data = canon::Versions {
        data: Hash128::ZERO,
        ..this.clone()
    };
    assert_ne!(another_data, this);
    for (versions, problem) in [(another_engine, "version"), (another_data, "data")] {
        save_of_build(&other, &versions, &snap);
        std::fs::copy(current.join("world.json"), other.join("world.json")).unwrap();
        for replay in [false, true] {
            let (exit, v) = verify(&other, replay);
            assert_eq!(exit, EXIT_VERSION, "{v}");
            assert_eq!(v["problems"], json!([problem]), "{v}");
            assert_eq!(v["record"]["ok"], true, "{v}");
            assert_eq!(v["snapshot_errors"], json!([]), "{v}");
            for stamp in ["snapshot_format", "names_generator"] {
                let stamp = &v["versions"][stamp];
                assert_eq!(
                    (&stamp["save"], &stamp["match"]),
                    (&Value::Null, &Value::Null),
                    "{v}"
                );
            }
            assert_eq!(v["world_file"], uncompared_world_file(), "{v}");
        }
    }
    let _ = std::fs::remove_dir_all(&current);
    let _ = std::fs::remove_dir_all(&other);
}

/// A replay refused for another reason than the build that wrote the save is a verification
/// failure (exit 2), not a version mismatch.
#[test]
fn a_replay_of_an_undecodable_snapshot_fails_verification() {
    let dir = new_save("undecodable");
    recommit(&dir, |snap| {
        snap.as_object_mut()
            .unwrap()
            .remove("state")
            .expect("the state is stored");
    });
    let (exit, v) = verify(&dir, true);
    assert_eq!(exit, EXIT_VERIFY, "{v}");
    assert_eq!(v["problems"], json!(["replay"]), "{v}");
    assert_eq!(v["replay"]["error"]["code"], "snapshot", "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A snapshot without a readable format number is a damaged save, not one of another build.
#[test]
fn a_snapshot_without_a_format_number_fails_verification() {
    let dir = new_save("no-format");
    recommit(&dir, |snap| {
        snap.as_object_mut()
            .unwrap()
            .remove("format")
            .expect("the format is stored");
    });
    let (exit, v) = verify(&dir, false);
    assert_eq!(exit, EXIT_VERIFY, "{v}");
    assert_eq!(v["problems"], json!(["snapshot"]), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The format of a snapshot that does not match its mark is not believed: exit 2, not 3.
#[test]
fn a_tampered_snapshot_is_not_a_version_mismatch() {
    let dir = new_save("tampered");
    let path = dir.join("snapshot.json");
    let mut snap: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    snap["format"] = json!(SNAPSHOT_FORMAT - 1);
    std::fs::write(&path, canon::to_canon_bytes(&snap).unwrap()).unwrap();
    let (exit, v) = verify(&dir, false);
    assert_eq!(exit, EXIT_VERIFY, "{v}");
    assert_eq!(v["problems"], json!(["snapshot_hash"]), "{v}");
    // Nothing of it was compared: null, not a match.
    for stamp in ["snapshot_format", "names_generator"] {
        let stamp = &v["versions"][stamp];
        assert_eq!(
            (&stamp["save"], &stamp["match"]),
            (&Value::Null, &Value::Null),
            "{v}"
        );
    }
    assert_eq!(v["world_file"], uncompared_world_file(), "{v}");
    // Nor is world.json blamed for a snapshot that is not even JSON.
    std::fs::write(&path, "not json").unwrap();
    let (exit, v) = verify(&dir, false);
    assert_eq!(exit, EXIT_VERIFY, "{v}");
    assert_eq!(v["problems"], json!(["snapshot_hash"]), "{v}");
    assert_eq!(v["world_file"], uncompared_world_file(), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The report of a world.json that had no snapshot value to be compared with.
fn uncompared_world_file() -> Value {
    json!({"present": true, "seed_match": null, "genesis_match": null, "config_match": null})
}

/// `we new` killed during genesis leaves a store without rows and without a snapshot. No command
/// opens it, so `verify` does not call it sound.
#[test]
fn a_save_without_a_snapshot_fails_verification() {
    let dir = std::env::temp_dir().join(format!("we-cli-cmd-{}-empty", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(DirStore::create(&dir, &we_world::engine::versions()).unwrap());
    let (exit, v) = verify(&dir, false);
    assert_eq!(exit, EXIT_VERIFY, "{v}");
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["problems"], json!(["empty"]), "{v}");
    let (exit, v) = verify(&dir, true);
    assert_eq!(exit, EXIT_VERIFY, "{v}");
    assert_eq!(v["problems"], json!(["empty", "replay"]), "{v}");
    assert_eq!(v["replay"]["error"]["code"], "empty", "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A snapshot of this format without a readable names generator hash is damaged (the engine
/// refuses it), also without `--replay`.
#[test]
fn a_snapshot_without_a_names_generator_hash_fails_verification() {
    let dir = new_save("no-names");
    for hash in [None, Some("xyz")] {
        recommit(&dir, |snap| {
            let snap = snap.as_object_mut().unwrap();
            match hash {
                None => snap.remove("names_generator").expect("the hash is stored"),
                Some(h) => snap
                    .insert("names_generator".into(), json!(h))
                    .unwrap_or_default(),
            };
        });
        let (exit, v) = verify(&dir, false);
        assert_eq!(exit, EXIT_VERIFY, "{hash:?}: {v}");
        assert_eq!(v["problems"], json!(["snapshot"]), "{hash:?}: {v}");
        let names = &v["versions"]["names_generator"];
        assert_eq!(
            (&names["save"], &names["match"]),
            (&Value::Null, &Value::Null),
            "{v}"
        );
        let detail = v["snapshot_errors"][0]["detail"]
            .as_str()
            .expect("a detail");
        assert!(detail.contains("names_generator"), "{detail}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A genesis spec that does not decode is a problem of the snapshot, not of an intact
/// world.json; in a snapshot of another format it is no problem at all (that build knows it).
#[test]
fn an_undecodable_snapshot_spec_does_not_blame_the_world_file() {
    let dir = new_save("spec-key");
    recommit(&dir, |snap| snap["spec"]["gone_key"] = json!(1));
    let (exit, v) = verify(&dir, false);
    assert_eq!(exit, EXIT_VERIFY, "{v}");
    assert_eq!(v["problems"], json!(["snapshot"]), "{v}");
    let detail = v["snapshot_errors"][0]["detail"]
        .as_str()
        .expect("a detail");
    assert!(detail.contains("gone_key"), "{detail}");
    assert_eq!(v["world_file"]["seed_match"], true, "{v}");
    assert_eq!(v["world_file"]["genesis_match"], Value::Null, "{v}");

    recommit(&dir, |snap| snap["format"] = json!(SNAPSHOT_FORMAT - 1));
    let (exit, v) = verify(&dir, false);
    assert_eq!(exit, EXIT_VERSION, "{v}");
    assert_eq!(v["problems"], json!(["version_mismatch"]), "{v}");
    assert_eq!(v["snapshot_errors"], json!([]), "{v}");
    assert_eq!(v["world_file"], uncompared_world_file(), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `we rollback --to` a save point of another build exits with the version code (3) and names what
/// differs, as opening such a save does (ARCHITECTURE.md 10.2, s05 8.10).
#[test]
fn a_rollback_to_a_save_point_of_another_build_exits_with_the_version_code() {
    let cases = [
        ("names_generator", json!("5a".repeat(16)), "names_generator"),
        ("format", json!(SNAPSHOT_FORMAT - 1), "version_mismatch"),
    ];
    for (key, value, code) in cases {
        let dir = new_save(&format!("rollback-{key}"));
        // The save point has one stamp changed; the current snapshot stays one of this build.
        let mut record = Record::open(DirStore::open(&dir).unwrap()).unwrap();
        let current = record.load_snapshot().unwrap().expect("a snapshot");
        let mut snap: Value = serde_json::from_slice(&current).unwrap();
        assert_ne!(snap[key], value, "{key}: the stamp is changed");
        snap[key] = value;
        let bytes = canon::to_canon_bytes(&snap).unwrap();
        let seq = record
            .commit(Some(SnapshotWrite { bytes, keep: true }))
            .unwrap()
            .seq;
        record
            .commit(Some(SnapshotWrite {
                bytes: current.clone(),
                keep: false,
            }))
            .unwrap();
        drop(record);
        let err = cmd_rollback(&RollbackArgs {
            dir: dir.clone(),
            to: Some(seq.0),
        })
        .expect_err(key);
        assert_eq!((err.exit, err.code), (EXIT_VERSION, code), "{key}: {err}");
        // Refused before the record was rewound: the current snapshot is still the one of this
        // build (the open before the refusal only appended its `Resumed` row).
        let record = Record::open(DirStore::open_read_only(&dir).unwrap()).unwrap();
        assert!(
            record.load_snapshot().unwrap() == Some(current),
            "{key}: the current snapshot is kept"
        );
        drop(record);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A commit interrupted before its snapshot was renamed: `we run --save-every` finishes it, as
/// plain `we run` does, and goes on from the committed snapshot: a key the run does not override
/// keeps its committed value, not that of the stale `snapshot.json`.
#[test]
fn a_run_with_a_changed_config_repairs_an_interrupted_commit() {
    let dir = new_save("interrupted");
    let path = dir.join("snapshot.json");
    let old = std::fs::read(&path).unwrap();
    let committed_days = saved_config(&dir).unwrap().skip_threshold_days + 1;
    recommit(&dir, |snap| {
        snap["cfg"]["snapshot_every_rows"] = json!(77);
        snap["cfg"]["skip_threshold_days"] = json!(committed_days);
    });
    std::fs::rename(&path, dir.join("snapshot.json.pending")).unwrap();
    std::fs::write(&path, old).unwrap();
    let (mut input, mut out) = (std::io::empty(), Vec::<u8>::new());
    let mut io = Io {
        input: &mut input,
        out: &mut out,
        pretty: false,
    };
    let ran = cmd_run(&run_args(&dir, 30, Some(100)), &mut io).unwrap();
    assert_eq!(ran.exit, EXIT_OK);
    let cfg = saved_config(&dir).unwrap();
    assert_eq!(cfg.snapshot_every_rows, 100);
    assert_eq!(cfg.skip_threshold_days, committed_days);
    let (exit, v) = verify(&dir, true);
    assert_eq!((exit, &v["problems"]), (EXIT_OK, &json!([])), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run refused for its span writes nothing: the changed configuration it came with is not
/// stored for the runs after it.
#[test]
fn a_run_with_a_bad_span_keeps_the_saved_config() {
    let dir = new_save("bad-span");
    let saved = saved_config(&dir).unwrap();
    let head = || DirStore::open_read_only(&dir).unwrap().head().seq;
    let before = head();
    let (every, days) = (saved.snapshot_every_rows + 1, saved.skip_threshold_days + 1);
    let file = dir.with_extension("cfg.json");
    std::fs::write(&file, json!({"skip_threshold_days": days}).to_string()).unwrap();
    let (mut input, mut out) = (std::io::empty(), Vec::<u8>::new());
    let mut io = Io {
        input: &mut input,
        out: &mut out,
        pretty: false,
    };
    let span = |days, years, minutes, until: Option<&str>| SpanArgs {
        days,
        years,
        minutes,
        until: until.map(String::from),
    };
    let mut args = RunArgs {
        config: Some(file.clone()),
        ..run_args(&dir, 1, Some(every))
    };
    for bad in [
        span(Some(-1.0), None, None, None),
        span(None, Some(f64::NAN), None, None),
        span(None, None, Some(-1), None),
        span(None, None, None, Some("garbage")),
        span(None, None, None, None),
    ] {
        args.span = bad;
        let err = cmd_run(&args, &mut io).unwrap_err();
        assert_eq!(
            (err.exit, err.code),
            (EXIT_USAGE, "span"),
            "{:?}: {err}",
            args.span
        );
        assert_eq!(saved_config(&dir).unwrap(), saved, "{:?}", args.span);
        assert_eq!(head(), before, "{:?}", args.span);
    }
    // With a good span the same changes are stored.
    args.span = span(None, None, Some(1), None);
    cmd_run(&args, &mut io).unwrap();
    let cfg = saved_config(&dir).unwrap();
    assert_eq!(
        (cfg.snapshot_every_rows, cfg.skip_threshold_days),
        (every, days)
    );
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `we verify` beside a writer that commits between the open and the check: the pass is repeated.
#[test]
fn verify_beside_a_writer_finds_no_damage() {
    let dir = new_save("verify-beside-writer");
    let every = saved_config(&dir).unwrap().snapshot_every_rows + 1;
    let mut torn = Vec::new();
    let check = read_unless_torn(
        || DirStore::open_read_only(&dir).map_err(CliError::from),
        |store| {
            if torn.is_empty() {
                recommit(&dir, |snap| {
                    snap["cfg"]["snapshot_every_rows"] = json!(every)
                });
            }
            let c = check_record(store);
            torn.push(c.torn);
            c
        },
        |c| c.torn,
    )
    .unwrap();
    assert_eq!(
        torn,
        [true, false],
        "the race is real, and the second pass is whole"
    );
    assert!(check.problems.is_empty(), "{:?}", check.problems);
    assert!(check.snapshot_readable && check.version_ok && check.data_ok);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run refused for its target writes nothing either: the changed configuration would else hold
/// for every run after it.
#[test]
fn a_refused_target_keeps_the_saved_config() {
    let dir = new_save("bad-target");
    let saved = saved_config(&dir).unwrap();
    let head = || DirStore::open_read_only(&dir).unwrap().head().seq;
    let now = || {
        let store = DirStore::open_read_only(&dir).unwrap();
        Engine::open_read_only(store, None).unwrap().now()
    };
    let (before, start) = (head(), now());
    let every = saved.snapshot_every_rows + 1;
    let (mut input, mut out) = (std::io::empty(), Vec::<u8>::new());
    let mut io = Io {
        input: &mut input,
        out: &mut out,
        pretty: false,
    };
    let past = start.checked_add(Span::minutes(-1)).unwrap();
    for (years, until, code) in [
        (Some(10_001.0), None, "span_too_long"),
        (None, Some(past.to_string()), "past_target"),
    ] {
        let mut args = run_args(&dir, 1, Some(every));
        args.span = SpanArgs {
            days: None,
            years,
            minutes: None,
            until,
        };
        let err = cmd_run(&args, &mut io).unwrap_err();
        assert_eq!((err.exit, err.code), (EXIT_USAGE, code), "{err}");
        assert_eq!(saved_config(&dir).unwrap(), saved, "{code}");
        assert_eq!(head(), before, "{code}: not even a `Resumed` row");
    }
    // With a good target the same change is stored.
    cmd_run(&run_args(&dir, 1, Some(every)), &mut io).unwrap();
    assert_eq!(saved_config(&dir).unwrap().snapshot_every_rows, every);
    assert_eq!(now(), start.checked_add(Span::minutes(1)).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_longest_run_is_allowed_and_one_minute_more_is_not() {
    let now = Instant::at_minute(1000);
    let most = MAX_RUN_YEARS * MINUTES_PER_YEAR;
    assert_eq!(most, 5_256_000_000);
    let run = |minutes: i64, live: bool| RunEnd::After(Span::minutes(minutes)).allowed(now, live);
    assert_eq!(run(most, false).unwrap(), Instant::at_minute(1000 + most));
    let err = run(most + 1, false).unwrap_err();
    assert_eq!((err.exit, err.code), (EXIT_USAGE, "span_too_long"), "{err}");
    // A live run is cut into slices.
    assert!(run(most, true).is_ok() && run(most + 1, true).is_ok());
    // The instant of the clock itself is no past.
    assert_eq!(RunEnd::At(now).allowed(now, false).unwrap(), now);
}

/// After a writer that did not close, the snapshot is behind the log; the clock is that of the log.
#[test]
fn the_target_is_measured_from_the_last_committed_instant() {
    let dir = new_save("target-after-crash");
    let saved = saved_config(&dir).unwrap();
    let mut e = open_engine(open_dir(&dir).unwrap(), None).unwrap();
    let start = e.now();
    e.advance(Span::minutes(60)).unwrap();
    drop(e);
    let (mut input, mut out) = (std::io::empty(), Vec::<u8>::new());
    let mut io = Io {
        input: &mut input,
        out: &mut out,
        pretty: false,
    };
    let mut args = run_args(&dir, 1, Some(saved.snapshot_every_rows + 1));
    args.span = SpanArgs {
        days: None,
        years: None,
        minutes: None,
        until: Some(start.checked_add(Span::minutes(30)).unwrap().to_string()),
    };
    let err = cmd_run(&args, &mut io).unwrap_err();
    assert_eq!((err.exit, err.code), (EXIT_USAGE, "past_target"), "{err}");
    assert_eq!(saved_config(&dir).unwrap(), saved);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `we run` takes the writer lock before it reads the saved configuration: while another writer
/// holds the save, the lock is reported, not a mistake in the changes to that configuration.
#[test]
fn a_run_with_a_changed_config_takes_the_writer_lock_first() {
    let dir = new_save("run-locked");
    let (mut input, mut out) = (std::io::empty(), Vec::<u8>::new());
    let mut io = Io {
        input: &mut input,
        out: &mut out,
        pretty: false,
    };
    let args = run_args(&dir, 1, Some(0));
    let writer = open_dir(&dir).unwrap();
    let err = cmd_run(&args, &mut io).unwrap_err();
    assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "locked"), "{err}");
    drop(writer);
    let err = cmd_run(&args, &mut io).unwrap_err();
    assert_eq!((err.exit, err.code), (EXIT_USAGE, "save_every"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save points that cannot be listed are reported as such, not as an empty list. For `inspect`
/// that is a failure of the store (exit 4), not of the command line (exit 1).
#[test]
fn unreadable_save_points_fail_verification_with_the_error() {
    let dir = new_save("kept");
    let kept = dir.join("kept");
    std::fs::remove_dir_all(&kept).unwrap();
    std::fs::write(&kept, "not a directory").unwrap();
    let (exit, v) = verify(&dir, false);
    assert_eq!(exit, EXIT_VERIFY, "{v}");
    assert_eq!(v["problems"], json!(["kept_missing"]), "{v}");
    assert!(v["record"]["save_points"]["error"].is_string(), "{v}");
    let err = cmd_inspect(&InspectArgs {
        dir: dir.clone(),
        what: None,
    })
    .unwrap_err();
    assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "store"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An anchor that cannot be written after a durable commit does not fail the command, so the result
/// says so, and `verify` reads it from the files as long as it lasts.
#[test]
fn an_anchor_that_cannot_be_written_is_in_the_result_and_in_verify() {
    let dir = new_save("anchor-lag");
    let mut record = Record::open(DirStore::open(&dir).unwrap()).unwrap();
    let bytes = record.load_snapshot().unwrap().expect("a snapshot");
    let to = record
        .commit(Some(SnapshotWrite { bytes, keep: true }))
        .unwrap()
        .seq
        .0;
    drop(record);
    let run = || {
        let (mut input, mut out) = (std::io::empty(), Vec::<u8>::new());
        let mut io = Io {
            input: &mut input,
            out: &mut out,
            pretty: false,
        };
        cmd_run(&run_args(&dir, 1, None), &mut io)
            .unwrap()
            .value
            .expect("a summary")
    };
    let rollback = || {
        let args = RollbackArgs {
            dir: dir.clone(),
            to: Some(to),
        };
        cmd_rollback(&args).unwrap().value.expect("a result")
    };
    // A directory in place of the temporary file of the anchor: the old anchor stays.
    let blocked = dir.join("head.anchor.tmp");
    std::fs::create_dir(&blocked).unwrap();
    for (name, v) in [("run", run()), ("rollback", rollback())] {
        assert_eq!(v["ok"], true, "{name}: {v}");
        let lag = v["anchor_lag"].as_str().unwrap_or_default();
        assert!(lag.contains("anchor not written"), "{name}: {v}");
    }
    let (exit, v) = verify(&dir, true);
    assert_eq!((exit, &v["problems"]), (EXIT_OK, &json!([])), "{v}");
    let lag = v["record"]["anchor_lag"].as_str().unwrap_or_default();
    let head = v["record"]["head"].as_u64().expect("a head");
    assert_eq!(
        lag,
        format!("anchor at row {to}, head at row {head}"),
        "{v}"
    );
    // The next writer catches it up.
    std::fs::remove_dir(&blocked).unwrap();
    for (name, v) in [("run", run()), ("rollback", rollback())] {
        assert_eq!(v.get("anchor_lag"), Some(&Value::Null), "{name}: {v}");
    }
    let (_, v) = verify(&dir, false);
    assert_eq!(v["record"].get("anchor_lag"), Some(&Value::Null), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A failed close keeps the engine's error code instead of a general `store`.
#[test]
fn a_failed_close_keeps_the_engine_error() {
    let spec = GenesisSpec {
        persons: 2,
        ..Default::default()
    };
    let mut e = Engine::genesis(WorldSeed(78), &spec, base_config(true), MemStore::new()).unwrap();
    close(&mut e).unwrap();
    let mut e = Engine::open_read_only(e.into_store(), None).unwrap();
    let err = close(&mut e).unwrap_err();
    assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "read_only"), "{err}");
}
