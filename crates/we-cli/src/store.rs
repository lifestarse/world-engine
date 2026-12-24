//! Saves on disk (ARCHITECTURE.md 10.2): creating, opening, forking into memory, and the inputs
//! of a world (configuration and genesis spec files).
//!
//! * A writable open takes the save's writer lock (`DirStore::open`).
//! * Read-only commands (`inspect`, `config --dir`, `verify --replay`, `--dry-run`) never
//!   touch the directory: the committed log, the current snapshot, the kept snapshots and the
//!   checkpoints are copied into a `MemStore` and the engine is opened over that copy (`fork`).
//!   Opening an engine appends a `Resumed` row, so this is the only way to look at a save
//!   without writing to it (requests/we-cli.md item 2).
use crate::error::CliError;
use serde_json::Value;
use std::path::Path;
use we_contracts::genesis::GenesisSpec;
use we_core::canon;
use we_core::id::EventSeq;
use we_core::record::{DirStore, EventStore, MemStore, Record, RowBody, SnapshotWrite};
use we_world::{Engine, EngineConfig};

/// \[NEW\] File the CLI writes next to the store: the rest of the 10.2 manifest (seed, genesis
/// spec, configuration) for tools that do not open the engine. The engine never reads it.
pub const WORLD_FILE: &str = "world.json";

/// Rows read per store call when forking.
const CHUNK: u64 = 50_000;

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

/// The configuration stored in a save's current snapshot (the `cfg` field), without opening the
/// engine.
pub fn saved_config(dir: &Path) -> Result<EngineConfig, CliError> {
    let store = DirStore::open_read_only(dir)?;
    let bytes = store
        .current_snapshot()?
        .ok_or_else(|| CliError::runtime("empty", "the save has no snapshot"))?;
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|e| CliError::verify("snapshot", e.to_string()))?;
    let cfg = v
        .get("cfg")
        .cloned()
        .ok_or_else(|| CliError::verify("snapshot", "no cfg in the snapshot"))?;
    let raw = serde_json::to_vec(&cfg).map_err(|e| CliError::verify("snapshot", e.to_string()))?;
    canon::from_json_bytes::<EngineConfig>(&raw)
        .map_err(|e| CliError::verify("snapshot", e.to_string()))
}

/// The genesis spec stored in a save's current snapshot (its `spec` field), None without a
/// snapshot. This stands in for `Engine::spec()` (requests/we-cli.md item 3).
pub fn saved_spec(dir: &Path) -> Result<Option<GenesisSpec>, CliError> {
    let store = DirStore::open_read_only(dir)?;
    let Some(bytes) = store.current_snapshot()? else {
        return Ok(None);
    };
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|e| CliError::verify("snapshot", e.to_string()))?;
    let spec = v
        .get("spec")
        .cloned()
        .ok_or_else(|| CliError::verify("snapshot", "no spec in the snapshot"))?;
    serde_json::from_value::<GenesisSpec>(spec)
        .map(Some)
        .map_err(|e| CliError::verify("snapshot", e.to_string()))
}

/// The seed stored in a save's current snapshot.
pub fn saved_seed(dir: &Path) -> Result<Option<u64>, CliError> {
    let store = DirStore::open_read_only(dir)?;
    let Some(bytes) = store.current_snapshot()? else {
        return Ok(None);
    };
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|e| CliError::verify("snapshot", e.to_string()))?;
    Ok(v.get("seed").and_then(Value::as_u64))
}

/// Refuses a save whose current snapshot is of another format (exit 3): the manifest versions do not
/// carry that number. As in `Engine::open`, the snapshot is checked against its mark first: the
/// number in a damaged snapshot is not believed (`corrupt`, exit 2).
pub fn check_snapshot(dir: &Path) -> Result<(), CliError> {
    let record = Record::open(DirStore::open_read_only(dir)?)?;
    if let Some(bytes) = record.load_snapshot()? {
        we_world::persist::check_snapshot_format(&bytes)?;
    }
    Ok(())
}

/// Copies a save into memory without writing to it (see the module docs). Fails with a
/// verification error when a snapshot does not match its mark.
pub fn fork(dir: &Path) -> Result<MemStore, CliError> {
    let src = DirStore::open_read_only(dir)?;
    copy_store(&src)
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
        "versions": crate::json::val(&we_world::engine::versions()),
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
    use serde_json::json;

    #[test]
    fn merge_is_recursive_on_objects_only() {
        let mut a = json!({"x": 1, "o": {"a": 1, "b": 2}, "l": [1, 2]});
        merge(&mut a, json!({"o": {"b": 3}, "l": [9], "n": null}));
        assert_eq!(
            a,
            json!({"x": 1, "o": {"a": 1, "b": 3}, "l": [9], "n": null})
        );
    }

    /// The format number counts only in a snapshot that matches its mark: edited in the file alone
    /// it is damage (exit 2), as for every command that opens the world; committed, it is another
    /// build's save (exit 3).
    #[test]
    fn a_tampered_snapshot_format_is_damage_not_a_version_mismatch() {
        use crate::error::{EXIT_OK, EXIT_VERIFY, EXIT_VERSION};
        let dir = std::env::temp_dir().join(format!("we-cli-store-{}-format", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let spec = GenesisSpec {
            persons: 2,
            ..Default::default()
        };
        let mut e = Engine::genesis(
            we_core::id::WorldSeed(5),
            &spec,
            EngineConfig::bare(),
            DirStore::create(&dir, &we_world::engine::versions()).unwrap(),
        )
        .unwrap();
        e.close().unwrap();
        drop(e);
        let verify = || {
            let args = crate::args::VerifyArgs {
                dir: dir.clone(),
                replay: false,
            };
            let out = crate::commands::cmd_verify(&args).unwrap();
            (out.exit, out.value.expect("a report"))
        };
        check_snapshot(&dir).unwrap();
        let (exit, v) = verify();
        assert_eq!(exit, EXIT_OK, "{v}");

        let path = dir.join("snapshot.json");
        let sound = std::fs::read(&path).unwrap();
        let mut snap: Value = serde_json::from_slice(&sound).unwrap();
        snap["format"] = json!(we_world::engine::SNAPSHOT_FORMAT - 1);
        let bytes = canon::to_canon_bytes(&snap).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let e = check_snapshot(&dir).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERIFY, "corrupt"), "{e}");
        let (exit, v) = verify();
        assert_eq!(exit, EXIT_VERIFY, "{v}");
        let problems = v["problems"].as_array().expect("a list");
        assert!(problems.contains(&json!("snapshot_hash")), "{v}");
        assert!(!problems.contains(&json!("snapshot_format")), "{v}");

        std::fs::write(&path, &sound).unwrap();
        let mut record = Record::open(open_dir(&dir).unwrap()).unwrap();
        record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .unwrap();
        drop(record);
        let e = check_snapshot(&dir).unwrap_err();
        assert_eq!((e.exit, e.code), (EXIT_VERSION, "version_mismatch"), "{e}");
        assert_eq!(verify().0, EXIT_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_memory_store_copies_into_an_equal_world() {
        let spec = GenesisSpec {
            persons: 2,
            ..Default::default()
        };
        let mut e = Engine::genesis(
            we_core::id::WorldSeed(5),
            &spec,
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
