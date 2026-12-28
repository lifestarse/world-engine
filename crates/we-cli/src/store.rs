//! Saves on disk (ARCHITECTURE.md 10.2): creating, opening, forking into memory, and the inputs
//! of a world (configuration and genesis spec files).
//!
//! * A writable open takes the save's writer lock (`DirStore::open`).
//! * Read-only commands (`inspect`, `verify --replay`, `rollback` without `--to`) open the save
//!   itself with `Engine::open_read_only`, which writes nothing (requests/we-cli.md item 2). They go
//!   through `read_save`, so what they read belongs to one moment of the save, whatever a writer
//!   commits meanwhile.
//! * `--dry-run` (`serve`, `observe`) never touches the directory: the committed log, the
//!   current snapshot, the kept snapshots and the checkpoints are copied into a `MemStore` and
//!   the engine runs over that copy (`fork`).
use crate::error::CliError;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::path::Path;
use we_contracts::genesis::GenesisSpec;
use we_core::canon::{Hash128, Versions};
use we_core::id::EventSeq;
use we_core::record::{DirStore, EventStore, MemStore, Record, RowBody, SnapshotWrite, StoreError};
use we_world::engine::{versions, SNAPSHOT_FORMAT};
use we_world::{Engine, EngineConfig, LoadError};

/// \[NEW\] File the CLI writes next to the store: the rest of the 10.2 manifest (seed, genesis
/// spec, configuration) for tools that do not open the engine. The engine never reads it.
pub const WORLD_FILE: &str = "world.json";

/// Rows read per store call when forking.
const CHUNK: u64 = 50_000;

/// How many times a save is read whose snapshot a live writer keeps replacing.
const SNAPSHOT_READS: u32 = 8;

/// Merges `over` into `base`: objects key by key (recursively), everything else replaced.
pub fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(slot) if slot.is_object() && v.is_object() => merge(slot, v),
                    _ => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (slot, v) => *slot = v,
    }
}

fn read_json(path: &Path, what: &'static str) -> Result<Value, CliError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| CliError::usage(what, format!("{}: {e}", path.display())))?;
    serde_json::from_str(&text)
        .map_err(|e| CliError::usage(what, format!("{}: {e}", path.display())))
}

/// A configuration: `base` (the defaults, the bare preset or a save's own), then the keys of the
/// file merged over it. Unknown keys are refused (`deny_unknown_fields`), invalid values too.
pub fn config_from(base: &EngineConfig, file: Option<&Path>) -> Result<EngineConfig, CliError> {
    let cfg = match file {
        None => base.clone(),
        Some(p) => {
            let over = read_json(p, "config")?;
            if !over.is_object() {
                return Err(CliError::usage(
                    "config",
                    "the config file must hold a JSON object",
                ));
            }
            let mut v = serde_json::to_value(base)
                .map_err(|e| CliError::runtime("config", e.to_string()))?;
            merge(&mut v, over);
            serde_json::from_value::<EngineConfig>(v)
                .map_err(|e| CliError::usage("config", format!("{}: {e}", p.display())))?
        }
    };
    let errs = cfg.errors();
    if !errs.is_empty() {
        return Err(CliError::usage("config", errs.join("; ")));
    }
    Ok(cfg)
}

/// The base configuration: `EngineConfig::default()` or, with `bare`, `EngineConfig::bare()`.
pub fn base_config(bare: bool) -> EngineConfig {
    if bare {
        EngineConfig::bare()
    } else {
        EngineConfig::default()
    }
}

/// A genesis spec from a file (missing keys take their defaults); `persons` overrides the count.
pub fn genesis_from(file: Option<&Path>, persons: Option<u32>) -> Result<GenesisSpec, CliError> {
    let mut spec = match file {
        None => GenesisSpec::default(),
        Some(p) => serde_json::from_value::<GenesisSpec>(read_json(p, "genesis_spec")?)
            .map_err(|e| CliError::usage("genesis_spec", format!("{}: {e}", p.display())))?,
    };
    if let Some(n) = persons {
        spec.persons = n;
    }
    Ok(spec)
}

/// The error of a save another build wrote: the same code and text as `Engine::open` gives.
fn other_build(save: String, engine: String) -> CliError {
    LoadError::VersionMismatch { save, engine }.into()
}

fn parse_snapshot(bytes: &[u8]) -> Result<Value, CliError> {
    serde_json::from_slice(bytes).map_err(|e| CliError::verify("snapshot", e.to_string()))
}

/// The current snapshot of a save as JSON, read without opening the engine; None without a
/// snapshot. For `verify`, which reports the versions and the snapshot's mark itself: nothing is
/// checked here.
pub fn saved_snapshot(dir: &Path) -> Result<Option<Value>, CliError> {
    DirStore::open_read_only(dir)?
        .current_snapshot()?
        .map(|bytes| parse_snapshot(&bytes))
        .transpose()
}

/// One top-level field of a parsed snapshot.
fn snapshot_field<T: DeserializeOwned>(snap: &Value, key: &str) -> Result<T, CliError> {
    let v = snap
        .get(key)
        .ok_or_else(|| CliError::verify("snapshot", format!("no {key} in the snapshot")))?;
    <T as serde::Deserialize>::deserialize(v)
        .map_err(|e| CliError::verify("snapshot", format!("{key}: {e}")))
}

/// The format number of a parsed snapshot. Only this field is read: a snapshot of another format
/// need not decode as this build's.
pub fn snapshot_format(snap: &Value) -> Result<u32, CliError> {
    snapshot_field(snap, "format")
}

/// The seed stored in a parsed snapshot.
pub fn snapshot_seed(snap: &Value) -> Result<u64, CliError> {
    snapshot_field(snap, "seed")
}

/// The genesis spec stored in a parsed snapshot.
pub fn snapshot_spec(snap: &Value) -> Result<GenesisSpec, CliError> {
    snapshot_field(snap, "spec")
}

/// The configuration stored in a parsed snapshot.
pub fn snapshot_config(snap: &Value) -> Result<EngineConfig, CliError> {
    snapshot_field(snap, "cfg")
}

/// The names generator hash stored in a parsed snapshot of this build's format (s05 8.10).
pub fn snapshot_names_generator(snap: &Value) -> Result<Hash128, CliError> {
    snapshot_field(snap, "names_generator")
}

/// The configuration of a save, read without opening the engine. The checks are those of
/// `Engine::open`, in its order: the versions, the snapshot against its mark in the log, then the
/// snapshot format. So a damaged snapshot is a verification failure (exit 2) whatever format it
/// shows, and a save of another build is refused (exit 3) before its configuration is decoded: the
/// keys of that build may be unknown here. Nothing is written and no lock is taken, so a writer may
/// commit during the read (`committed_snapshot`); the snapshot of an interrupted commit is read as
/// committed (`DirStore::current_snapshot`).
pub fn saved_config(dir: &Path) -> Result<EngineConfig, CliError> {
    let snap = parse_snapshot(&committed_snapshot(|| open_this_build(dir))?)?;
    let format = snapshot_format(&snap)?;
    if format != SNAPSHOT_FORMAT {
        return Err(other_build(
            format!("snapshot format {format}"),
            format!("snapshot format {SNAPSHOT_FORMAT}"),
        ));
    }
    snapshot_config(&snap)
}

/// The log of a save, opened read-only and refused if another build wrote it.
fn open_this_build(dir: &Path) -> Result<Record<DirStore>, CliError> {
    let record = Record::open(DirStore::open_read_only(dir)?)?;
    let have = record.versions()?.ok_or(StoreError::ManifestMissing)?;
    let want = versions();
    if have != want {
        let text = |v: &Versions| format!("{}/{}/{}/{}", v.format, v.engine, v.rng, v.data);
        return Err(other_build(text(&have), text(&want)));
    }
    Ok(record)
}

/// The current snapshot of a save, checked against its mark, while a writer may be committing.
/// `open` indexes the log first and the snapshot file is read after it, so a snapshot committed in
/// between does not match the mark indexed before. The writer makes the mark durable before it puts
/// the file in place: a log opened again then shows a new last mark, and the read is repeated on
/// it. A mismatch under an unchanged last mark is damage (`corrupt`). A save whose snapshot is
/// replaced during every read is `busy`, a runtime failure: nothing says that it is damaged.
fn committed_snapshot(
    mut open: impl FnMut() -> Result<Record<DirStore>, CliError>,
) -> Result<Vec<u8>, CliError> {
    let mut record = open()?;
    for _ in 0..SNAPSHOT_READS {
        let mismatch = match record.load_snapshot() {
            Ok(Some(bytes)) => return Ok(bytes),
            Ok(None) => return Err(CliError::runtime("empty", "the save has no snapshot")),
            Err(e @ StoreError::Corrupt(_)) => e,
            Err(e) => return Err(e.into()),
        };
        let again = open()?;
        if again.last_snapshot_seq() == record.last_snapshot_seq() {
            return Err(mismatch.into());
        }
        record = again;
    }
    Err(busy())
}

/// The error of a save whose snapshot was replaced during every read.
fn busy() -> CliError {
    CliError::runtime(
        "busy",
        format!("a writer replaced the snapshot during each of {SNAPSHOT_READS} reads; try again"),
    )
}

/// Reads a save that a writer may be committing to: `read` gets the store opened read-only, and what it returns
/// belongs to one moment of the save. Every command that needs more than the snapshot bytes goes through here.
pub fn read_save<T>(
    dir: &Path,
    read: impl FnMut(DirStore) -> Result<T, CliError>,
) -> Result<T, CliError> {
    read_unless_torn(
        || DirStore::open_read_only(dir).map_err(CliError::from),
        read,
        is_torn,
    )?
}

/// A mismatch between the snapshot and its mark: damage, or a snapshot committed during the read.
pub(crate) fn is_torn<T>(r: &Result<T, CliError>) -> bool {
    matches!(r, Err(e) if e.code == "corrupt")
}

/// The loop of `read_save`. The log is indexed first and the snapshot file read after it; the writer makes the mark
/// durable before it puts the file in place. So when a read looks `torn` and the log opened again has a `Snapshot` row
/// after the head that was read, the read is repeated. Without such a row the finding stands: rows alone excuse no
/// damage. A snapshot replaced during every read is `busy`.
pub(crate) fn read_unless_torn<T>(
    mut open: impl FnMut() -> Result<DirStore, CliError>,
    mut read: impl FnMut(DirStore) -> T,
    torn: impl Fn(&T) -> bool,
) -> Result<T, CliError> {
    let mut store = open()?;
    for _ in 0..SNAPSHOT_READS {
        let seen = store.head().seq;
        let got = read(store);
        if !torn(&got) {
            return Ok(got);
        }
        store = open()?;
        // Rows that cannot be read say nothing of a new snapshot: the finding stands.
        let replaced = store.rows(seen.next(), store.head().seq).is_ok_and(|rows| {
            rows.iter()
                .any(|r| matches!(r.body, RowBody::Snapshot { .. }))
        });
        if !replaced {
            return Ok(got);
        }
    }
    Err(busy())
}

/// Copies a save into memory without writing to it (see the module docs). Fails with a
/// verification error when a snapshot does not match its mark.
pub fn fork(dir: &Path) -> Result<MemStore, CliError> {
    read_save(dir, |src| copy_store(&src))
}

/// Copies any store into a `MemStore`.
pub fn copy_store<S: EventStore>(src: &S) -> Result<MemStore, CliError> {
    let mut mem = match src.manifest()? {
        Some(v) => MemStore::with_manifest(v),
        None => {
            return Err(CliError::verify(
                "manifest_missing",
                "the save has no manifest",
            ))
        }
    };
    let head = src.head();
    let mut rows = Vec::new();
    let mut next = 1u64;
    while next <= head.seq.0 {
        let to = (next + CHUNK - 1).min(head.seq.0);
        let got = src.rows(EventSeq(next), EventSeq(to))?;
        if got.is_empty() {
            return Err(CliError::verify(
                "corrupt",
                format!("rows {next}..{to} missing"),
            ));
        }
        next = got.last().map_or(to, |r| r.seq.0) + 1;
        rows.extend(got);
    }
    let last_snap = rows
        .iter()
        .rposition(|r| matches!(r.body, RowBody::Snapshot { .. }));
    let mut batch = Vec::new();
    for (i, row) in rows.into_iter().enumerate() {
        if matches!(row.body, RowBody::Checkpoint { .. }) {
            if let Some(b) = src.checkpoint(row.seq)? {
                mem.put_checkpoint(row.seq, &b)?;
            }
        }
        let snap = match row.body {
            RowBody::Snapshot { kept, .. } => Some(kept),
            _ => None,
        };
        let seq = row.seq;
        batch.push(row);
        if let Some(kept) = snap {
            let bytes = if Some(i) == last_snap {
                src.current_snapshot()?
            } else if kept {
                src.kept_snapshot(seq)?
            } else {
                None
            };
            if let Some(bytes) = bytes {
                mem.append(&batch, Some(&SnapshotWrite { bytes, keep: kept }))?;
                batch.clear();
            }
        }
    }
    mem.append(&batch, None)?;
    Ok(mem)
}

/// Opens an engine over a store (a version mismatch is exit 3, a bad save exit 2).
pub fn open_engine<S: EventStore>(
    store: S,
    cfg: Option<EngineConfig>,
) -> Result<Engine<S>, CliError> {
    Engine::open(store, cfg).map_err(CliError::from)
}

/// Opens a save for writing.
pub fn open_dir(dir: &Path) -> Result<DirStore, CliError> {
    DirStore::open(dir).map_err(CliError::from)
}

/// Writes the world file (seed, genesis spec, configuration, versions).
pub fn write_world_file(
    dir: &Path,
    seed: u64,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
) -> Result<(), CliError> {
    let v = serde_json::json!({
        "format": we_core::FORMAT_VERSION,
        "seed": seed,
        "genesis": crate::json::val(spec),
        "config": crate::json::val(cfg),
        "versions": crate::json::val(&versions()),
    });
    let text = crate::json::render(&v, true);
    let tmp = dir.join(format!("{WORLD_FILE}.tmp"));
    std::fs::write(&tmp, text.as_bytes())?;
    std::fs::rename(&tmp, dir.join(WORLD_FILE))?;
    Ok(())
}

/// Reads the world file, if present.
pub fn read_world_file(dir: &Path) -> Result<Option<Value>, CliError> {
    let p = dir.join(WORLD_FILE);
    if !p.exists() {
        return Ok(None);
    }
    read_json(&p, "world_file").map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{EXIT_RUNTIME, EXIT_VERIFY, EXIT_VERSION};
    use serde_json::json;
    use std::path::PathBuf;

    fn two_persons() -> GenesisSpec {
        GenesisSpec {
            persons: 2,
            ..Default::default()
        }
    }

    /// A closed bare save (seed 5) in a fresh temp directory; the writer lock is released.
    fn bare_save(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("we-cli-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = DirStore::create(&dir, &versions()).unwrap();
        let seed = we_core::id::WorldSeed(5);
        let mut e = Engine::genesis(seed, &two_persons(), EngineConfig::bare(), store).unwrap();
        e.close().unwrap();
        dir
    }

    /// Commits the current snapshot again, changed by `change` (a valid record commit).
    fn recommit(dir: &Path, change: impl FnOnce(&mut Value)) {
        let mut record = Record::open(DirStore::open(dir).unwrap()).unwrap();
        let mut snap = parse_snapshot(&record.load_snapshot().unwrap().unwrap()).unwrap();
        change(&mut snap);
        let bytes = we_core::canon::to_canon_bytes(&snap).unwrap();
        record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .unwrap();
    }

    fn engine_error(dir: &Path) -> CliError {
        let store = DirStore::open_read_only(dir).unwrap();
        Engine::open_read_only(store, None)
            .err()
            .expect("the engine refuses the save")
            .into()
    }

    #[test]
    fn the_inputs_of_a_save_are_read_from_one_parsed_snapshot() {
        let dir = bare_save("inputs");
        let snap = saved_snapshot(&dir).unwrap().expect("a snapshot");
        assert_eq!(snapshot_format(&snap).unwrap(), SNAPSHOT_FORMAT);
        assert_eq!(snapshot_seed(&snap).unwrap(), 5);
        assert_eq!(snapshot_spec(&snap).unwrap(), two_persons());
        assert_eq!(snapshot_config(&snap).unwrap(), EngineConfig::bare());
        assert_eq!(
            snapshot_names_generator(&snap).unwrap(),
            we_world::engine::names_generator().unwrap()
        );
        assert_eq!(saved_config(&dir).unwrap(), EngineConfig::bare());
        let e = snapshot_seed(&json!({})).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERIFY, "snapshot"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_config_of_another_snapshot_format_is_a_version_mismatch() {
        let dir = bare_save("format");
        // An unknown key in a snapshot of this format is a bad snapshot.
        recommit(&dir, |s| s["cfg"]["gone_key"] = json!(1));
        let e = saved_config(&dir).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERIFY, "snapshot"), "{e}");
        // The same key in a snapshot of another format is that build's: exit 3, as the engine.
        recommit(&dir, |s| s["format"] = json!(SNAPSHOT_FORMAT - 1));
        let e = saved_config(&dir).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERSION, "version_mismatch"), "{e}");
        assert_eq!(e, engine_error(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A snapshot that does not match its mark is damaged: neither its format number nor its
    /// configuration is believed, exactly as on `Engine::open`.
    #[test]
    fn the_config_of_a_tampered_snapshot_is_corrupt() {
        let dir = bare_save("tampered");
        let path = dir.join("snapshot.json");
        let sound = parse_snapshot(&std::fs::read(&path).unwrap()).unwrap();
        let every = EngineConfig::bare().snapshot_every_rows + 1;
        let changes = [
            ("/format", json!(SNAPSHOT_FORMAT - 1)),
            ("/cfg/snapshot_every_rows", json!(every)),
        ];
        for (key, value) in changes {
            let mut snap = sound.clone();
            *snap.pointer_mut(key).expect("the key is stored") = value;
            std::fs::write(&path, we_core::canon::to_canon_bytes(&snap).unwrap()).unwrap();
            let e = saved_config(&dir).unwrap_err();
            assert_eq!((e.exit, e.code), (EXIT_VERIFY, "corrupt"), "{key}: {e}");
            assert_eq!(e, engine_error(&dir), "{key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_config_of_another_engine_version_is_a_version_mismatch() {
        let dir = bare_save("manifest");
        recommit(&dir, |s| s["cfg"]["gone_key"] = json!(1));
        let path = dir.join("manifest.json");
        let mut m: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        m["engine"] = json!("another-engine");
        std::fs::write(&path, m.to_string()).unwrap();
        let e = saved_config(&dir).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERSION, "version_mismatch"), "{e}");
        assert!(e.detail.contains("another-engine"), "{e}");
        assert_eq!(e, engine_error(&dir));
        // Without a manifest the build that wrote the save is unknown.
        std::fs::remove_file(&path).unwrap();
        let e = saved_config(&dir).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERIFY, "manifest_missing"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The manifest and the log both name another build, whose configuration has a key unknown here.
    /// With the manifest.json of this build over that log the two disagree, which is reported too.
    #[test]
    fn the_config_of_a_save_another_build_wrote_is_not_decoded() {
        let bare = bare_save("other-build-source");
        let mut snap = saved_snapshot(&bare).unwrap().expect("a snapshot");
        snap["cfg"]["gone_key"] = json!(1);
        let bytes = we_core::canon::to_canon_bytes(&snap).unwrap();
        let other = Versions {
            engine: "another-engine".into(),
            ..versions()
        };
        let dir = bare.join("other-build");
        let mut record = Record::open(DirStore::create(&dir, &other).unwrap()).unwrap();
        record.stamp(other).unwrap();
        record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .unwrap();
        drop(record);
        let e = saved_config(&dir).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERSION, "version_mismatch"), "{e}");
        assert!(e.detail.contains("another-engine"), "{e}");
        assert_eq!(e, engine_error(&dir));

        std::fs::copy(bare.join("manifest.json"), dir.join("manifest.json")).unwrap();
        let e = saved_config(&dir).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERIFY, "manifest_mismatch"), "{e}");
        assert_eq!(e, engine_error(&dir));
        let _ = std::fs::remove_dir_all(&bare);
    }

    /// A commit interrupted before its snapshot was renamed: the read takes the committed snapshot,
    /// as the engine does, and repairs nothing. The lock of a writer does not stop the read.
    #[test]
    fn the_config_of_an_interrupted_commit_is_the_committed_one() {
        let dir = bare_save("interrupted");
        let every = EngineConfig::bare().snapshot_every_rows + 1;
        let path = dir.join("snapshot.json");
        let old = std::fs::read(&path).unwrap();
        recommit(&dir, |s| s["cfg"]["snapshot_every_rows"] = json!(every));
        let pending = dir.join("snapshot.json.pending");
        std::fs::rename(&path, &pending).unwrap();
        std::fs::write(&path, &old).unwrap();
        assert_eq!(saved_config(&dir).unwrap().snapshot_every_rows, every);
        let store = DirStore::open_read_only(&dir).unwrap();
        let e = Engine::open_read_only(store, None).unwrap();
        assert_eq!(e.config().snapshot_every_rows, every);
        assert_eq!(std::fs::read(&path).unwrap(), old, "nothing is repaired");
        assert!(pending.exists());
        let writer = open_dir(&dir).unwrap();
        assert!(!pending.exists(), "a writable open finishes the commit");
        assert_eq!(saved_config(&dir).unwrap().snapshot_every_rows, every);
        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `we config --dir` beside a writer that commits a snapshot after the log was indexed and
    /// before the snapshot file is read: the save is sound, and the new snapshot is the answer.
    #[test]
    fn a_snapshot_committed_during_the_read_is_not_corrupt() {
        let dir = bare_save("beside-writer");
        let every = EngineConfig::bare().snapshot_every_rows + 1;
        let mut opens = 0;
        let bytes = committed_snapshot(|| {
            let record = open_this_build(&dir)?;
            opens += 1;
            if opens == 1 {
                recommit(&dir, |s| s["cfg"]["snapshot_every_rows"] = json!(every));
                let e = record.load_snapshot().unwrap_err();
                assert!(matches!(e, StoreError::Corrupt(_)), "the race is real: {e}");
            }
            Ok(record)
        })
        .unwrap();
        assert_eq!(opens, 2);
        let cfg = snapshot_config(&parse_snapshot(&bytes).unwrap()).unwrap();
        assert_eq!(cfg.snapshot_every_rows, every);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A writer that replaces the snapshot during every read: the reads are bounded, and the sound
    /// save is not called corrupt.
    #[test]
    fn a_snapshot_replaced_during_every_read_is_busy() {
        let dir = bare_save("busy");
        let mut every = EngineConfig::bare().snapshot_every_rows;
        let e = committed_snapshot(|| {
            let record = open_this_build(&dir)?;
            every += 1;
            recommit(&dir, |s| s["cfg"]["snapshot_every_rows"] = json!(every));
            Ok(record)
        })
        .unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_RUNTIME, "busy"), "{e}");
        assert_eq!(saved_config(&dir).unwrap().snapshot_every_rows, every);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rows committed without a snapshot do not excuse a damaged one: its mark is still the last.
    #[test]
    fn a_tampered_snapshot_is_corrupt_while_a_writer_adds_rows() {
        let dir = bare_save("tampered-beside-writer");
        let path = dir.join("snapshot.json");
        let mut snap = parse_snapshot(&std::fs::read(&path).unwrap()).unwrap();
        snap["seed"] = json!(6);
        std::fs::write(&path, we_core::canon::to_canon_bytes(&snap).unwrap()).unwrap();
        let mut heads = Vec::new();
        let e = committed_snapshot(|| {
            let record = open_this_build(&dir)?;
            heads.push(record.head().seq);
            let mut writer = Record::open(open_dir(&dir)?)?;
            let at = writer.last_at();
            writer.add(at, RowBody::Seal { at });
            writer.commit(None)?;
            Ok(record)
        })
        .unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERIFY, "corrupt"), "{e}");
        assert_eq!(heads.len(), 2);
        assert!(heads[0] < heads[1], "the log grew between the reads");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `we inspect` and `--dry-run` beside a writer that commits a snapshot after the log was indexed:
    /// the read is repeated, and what it gives is all of the new moment.
    #[test]
    fn a_copy_made_beside_a_writer_is_of_one_moment() {
        let dir = bare_save("copy-beside-writer");
        let mut every = EngineConfig::bare().snapshot_every_rows;
        let open = || DirStore::open_read_only(&dir).map_err(CliError::from);
        let mut reads = 0;
        every += 1;
        let copy = read_unless_torn(
            open,
            |src| {
                reads += 1;
                if reads == 1 {
                    recommit(&dir, |s| s["cfg"]["snapshot_every_rows"] = json!(every));
                }
                copy_store(&src)
            },
            is_torn,
        )
        .unwrap()
        .unwrap();
        assert_eq!(reads, 2);
        assert_eq!(
            open_engine(copy, None)
                .unwrap()
                .config()
                .snapshot_every_rows,
            every
        );
        // The same with the engine opened on the save itself.
        let mut reads = 0;
        every += 1;
        let e = read_unless_torn(
            open,
            |src| {
                reads += 1;
                if reads == 1 {
                    recommit(&dir, |s| s["cfg"]["snapshot_every_rows"] = json!(every));
                }
                Engine::open_read_only(src, None).map_err(CliError::from)
            },
            is_torn,
        )
        .unwrap()
        .unwrap();
        assert_eq!((reads, e.config().snapshot_every_rows), (2, every));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_torn_at_every_read_is_busy() {
        let dir = bare_save("copy-busy");
        let mut every = EngineConfig::bare().snapshot_every_rows;
        let mut reads = 0;
        let e = read_save(&dir, |src| {
            reads += 1;
            every += 1;
            recommit(&dir, |s| s["cfg"]["snapshot_every_rows"] = json!(every));
            copy_store(&src)
        })
        .err()
        .expect("no read is of one moment");
        assert_eq!(reads, SNAPSHOT_READS);
        assert_eq!((e.exit, e.code), (EXIT_RUNTIME, "busy"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_save_is_not_excused_by_new_rows() {
        let dir = bare_save("copy-tampered");
        let path = dir.join("snapshot.json");
        let mut snap = parse_snapshot(&std::fs::read(&path).unwrap()).unwrap();
        snap["seed"] = json!(6);
        std::fs::write(&path, we_core::canon::to_canon_bytes(&snap).unwrap()).unwrap();
        let mut reads = 0;
        let e = read_save(&dir, |src| {
            reads += 1;
            let mut writer = Record::open(open_dir(&dir)?)?;
            let at = writer.last_at();
            writer.add(at, RowBody::Seal { at });
            writer.commit(None)?;
            copy_store(&src)
        })
        .err()
        .expect("the snapshot is damaged");
        assert_eq!(reads, 1);
        assert_eq!((e.exit, e.code), (EXIT_VERIFY, "corrupt"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_is_recursive_on_objects_only() {
        let mut a = json!({"x": 1, "o": {"a": 1, "b": 2}, "l": [1, 2]});
        merge(&mut a, json!({"o": {"b": 3}, "l": [9], "n": null}));
        assert_eq!(
            a,
            json!({"x": 1, "o": {"a": 1, "b": 3}, "l": [9], "n": null})
        );
    }

    /// A sound save on a disk that takes no more rows: an I/O failure (exit 4), not a damaged save.
    #[test]
    fn a_store_that_fails_during_the_open_is_a_runtime_failure() {
        let seed = we_core::id::WorldSeed(5);
        let mut e =
            Engine::genesis(seed, &two_persons(), EngineConfig::bare(), MemStore::new()).unwrap();
        e.close().unwrap();
        let mut store = e.into_store();
        store.fail_next_appends(1);
        let e = open_engine(store, None)
            .err()
            .expect("the open cannot commit its row");
        assert_eq!((e.exit, e.code), (EXIT_RUNTIME, "io"), "{e}");
    }

    #[test]
    fn a_memory_store_copies_into_an_equal_world() {
        let mut e = Engine::genesis(
            we_core::id::WorldSeed(5),
            &two_persons(),
            EngineConfig::bare(),
            MemStore::new(),
        )
        .unwrap();
        e.advance(we_core::time::Span::hours(2)).unwrap();
        let sp = e.save_point().unwrap();
        e.advance(we_core::time::Span::hours(1)).unwrap();
        e.close().unwrap();
        let fp = e.fingerprint().expect("fingerprint");
        let store = e.into_store();
        let copy = copy_store(&store).unwrap();
        assert_eq!(copy.head(), store.head());
        assert_eq!(copy.kept_seqs().unwrap(), vec![sp]);
        let again = open_engine(copy, None).unwrap();
        assert_eq!(again.fingerprint().expect("fingerprint"), fp);
    }
}
