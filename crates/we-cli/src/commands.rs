//! The subcommands of `we` (ARCHITECTURE.md 10.3). Every command prints JSON: progress lines as
//! compact JSON lines, the final object compact or, with `--pretty`, indented.
use crate::args::{
    Cmd, ConfigArgs, InspectArgs, InspectWhat, NewArgs, RollbackArgs, RunArgs, ServeArgs,
    VerifyArgs,
};
use crate::error::{CliError, EXIT_OK, EXIT_VERIFY, EXIT_VERSION};
use crate::inspect::{inspect_upto, Selector};
use crate::json::{
    days_span, parse_instant, parse_lat_lon, parse_person, parse_site, render, site_text, val,
    years_span,
};
use crate::store::{
    base_config, config_from, fork, genesis_from, open_dir, open_engine, read_world_file,
    saved_config, saved_seed, write_world_file,
};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::Path;
use we_contracts::genesis::GenesisSpec;
use we_core::id::{EventSeq, WorldSeed};
use we_core::record::{DirStore, EventStore, Record};
use we_core::time::{Instant, Span};
use we_world::engine::SNAPSHOT_FORMAT;
use we_world::{Engine, LoadError, StopReason};

/// \[NEW\] Most `advance` calls one `we run` makes (each deferral of a waiting controller costs
/// one); beyond it the run stops and reports `stalled`.
pub const MAX_RUN_CALLS: u64 = 5_000_000;

/// Input and output of a command.
pub struct Io<'a> {
    pub input: &'a mut dyn BufRead,
    pub out: &'a mut dyn Write,
    pub pretty: bool,
}

impl Io<'_> {
    /// Writes the final object (pretty if asked).
    pub fn emit(&mut self, v: &Value) -> Result<(), CliError> {
        writeln!(self.out, "{}", render(v, self.pretty))?;
        self.out.flush()?;
        Ok(())
    }
    /// Writes one JSON line (never pretty).
    pub fn line(&mut self, v: &Value) -> Result<(), CliError> {
        writeln!(self.out, "{}", render(v, false))?;
        Ok(())
    }
}

/// What a command produced: the final object (if any) and the exit code.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub value: Option<Value>,
    pub exit: i32,
}

impl Outcome {
    pub fn value(v: Value) -> Outcome {
        Outcome {
            value: Some(v),
            exit: EXIT_OK,
        }
    }
}

/// Clean exit of an engine: pending rows and a snapshot.
pub fn close<S: EventStore>(e: &mut Engine<S>) -> Result<u64, CliError> {
    e.close()
        .map(|s| s.0)
        .map_err(|x| CliError::runtime("store", x.to_string()))
}

/// Runs one parsed command.
pub fn dispatch(cmd: &Cmd, io: &mut Io<'_>) -> Result<Outcome, CliError> {
    match cmd {
        Cmd::New(a) => cmd_new(a),
        Cmd::Run(a) => cmd_run(a, io),
        Cmd::Inspect(a) => cmd_inspect(a),
        Cmd::Observe(a) => crate::observe::cmd_observe(a, io),
        Cmd::Serve(a) => cmd_serve(a, io),
        Cmd::Verify(a) => cmd_verify(a),
        Cmd::Rollback(a) => cmd_rollback(a),
        Cmd::Config(a) => cmd_config(a),
    }
}

fn remove_partial(dir: &Path, existed: bool) {
    if !existed {
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    // The directory was empty before `new`: everything in it is ours.
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let _ = if p.is_dir() {
                std::fs::remove_dir_all(&p)
            } else {
                std::fs::remove_file(&p)
            };
        }
    }
}

/// `we new`: creates the store, runs genesis, commits the first snapshot, writes the world file.
/// A failed genesis leaves no half-made save behind (the directory is restored to its state
/// before: absent or empty).
pub fn cmd_new(a: &NewArgs) -> Result<Outcome, CliError> {
    let dir: &Path = a
        .dir
        .as_deref()
        .or(a.out.as_deref())
        .ok_or_else(|| CliError::usage("dir", "give the save directory (positional or --out)"))?;
    let cfg = config_from(&base_config(a.bare), a.config.as_deref())?;
    let spec = genesis_from(a.genesis.as_deref(), a.persons)?;
    let data = match &a.data_dir {
        None => Value::Null,
        Some(d) => {
            if !d.is_dir() {
                return Err(CliError::usage(
                    "data_dir",
                    format!("{} is not a directory", d.display()),
                ));
            }
            json!({
                "path": d.display().to_string(),
                "used": false,
                "gap": "cli.data_dir.unused: v1 loads no data packs (DECISIONS 12)",
            })
        }
    };
    let existed = dir.exists();
    if existed {
        let mut rd = std::fs::read_dir(dir)?;
        if rd.next().is_some() {
            return Err(CliError::usage(
                "not_empty",
                format!("{} is not empty", dir.display()),
            ));
        }
    }
    let store = DirStore::create(dir, &we_world::engine::versions())?;
    let mut e = match Engine::genesis(WorldSeed(a.seed), &spec, cfg.clone(), store) {
        Ok(e) => e,
        Err(err) => {
            remove_partial(dir, existed);
            return Err(err.into());
        }
    };
    let head = close(&mut e)?;
    write_world_file(dir, a.seed, &spec, &cfg)?;
    let info = e.info().clone();
    Ok(Outcome::value(json!({
        "ok": true,
        "dir": dir.display().to_string(),
        "seed": a.seed,
        "now": val(&e.now()),
        "head": head,
        "fingerprint": val(&e.fingerprint()?),
        "genesis": val(&cfg.genesis),
        "home_site": site_text(info.home_site),
        "info": val(&info),
        "persons": e.god().state().people.len(),
        "data_dir": data,
    })))
}

/// The absolute end of a run.
pub fn run_target(span: &crate::args::SpanArgs, now: Instant) -> Result<Instant, CliError> {
    let usage = |e: String| CliError::usage("span", e);
    let d = if let Some(d) = span.days {
        days_span(d).map_err(usage)?
    } else if let Some(y) = span.years {
        years_span(y).map_err(usage)?
    } else if let Some(m) = span.minutes {
        if m < 0 {
            return Err(CliError::usage("span", "--minutes must be >= 0"));
        }
        Span::minutes(m)
    } else if let Some(u) = &span.until {
        return parse_instant(u).map_err(usage);
    } else {
        return Err(CliError::usage(
            "span",
            "give one of --days, --years, --minutes, --until",
        ));
    };
    now.checked_add(d)
        .ok_or_else(|| CliError::usage("span", "the run ends beyond the clock range"))
}

/// Advances an engine to `target`, deferring waiting controllers to the NPC policy unless
/// `no_defer`; `progress` receives one JSON line per `advance` call.
pub fn run_to<S: EventStore>(
    e: &mut Engine<S>,
    target: Instant,
    no_defer: bool,
    slice: Option<Span>,
    mut progress: impl FnMut(&Value) -> Result<(), CliError>,
) -> Result<Value, CliError> {
    let from = e.now();
    let head_before = e.head();
    let (mut events, mut deferred, mut calls) = (0u64, 0u64, 0u64);
    let mut controlled_died: Vec<u64> = Vec::new();
    let mut stopped = StopReason::BudgetSpent;
    let mut stalled = false;
    while e.now() < target {
        if calls >= MAX_RUN_CALLS {
            stalled = true;
            break;
        }
        let before = e.now();
        let rest = target.since(before);
        let span = slice.map_or(rest, |s| rest.min(s));
        let r = if no_defer { e.run_until_decision(span)? } else { e.advance(span)? };
        calls += 1;
        events += r.events;
        deferred += r.deferred;
        stopped = r.stopped;
        progress(&json!({"progress": crate::serve::report_json(&r)}))?;
        match r.stopped {
            StopReason::BudgetSpent => {
                if e.now() <= before && r.events == 0 {
                    stalled = true;
                    break;
                }
            }
            StopReason::NeedDecision => {
                if no_defer {
                    break;
                }
                for c in &r.waiting {
                    e.defer(*c)?;
                    deferred += 1;
                }
            }
            StopReason::ControlledPersonDied(c) => controlled_died.push(c.0),
            StopReason::WorldEnded => break,
        }
    }
    // A decision met at the very end was deferred: the run reached its end.
    if stopped == StopReason::NeedDecision && !no_defer && e.now() >= target {
        stopped = StopReason::BudgetSpent;
    }
    // Everyone who died during the run, NPCs included (life:WB-14), from the committed record.
    let deaths = e.god().deaths(head_before.next(), e.head())?;
    Ok(json!({
        "from": val(&from),
        "target": val(&target),
        "now": val(&e.now()),
        "stopped": val(&stopped),
        "events": events,
        "calls": calls,
        "deferred": deferred,
        "controlled_died": controlled_died,
        "deaths": deaths.iter().map(|p| crate::json::person_text(*p)).collect::<Vec<_>>(),
        "stalled": stalled,
        "waiting": e.waiting().iter().map(|c| c.0).collect::<Vec<_>>(),
    }))
}

/// Keys of the configuration that define the world itself (`we_world::EngineConfig::WORLD_KEYS`).
pub const WORLD_KEYS: &[&str] = we_world::EngineConfig::WORLD_KEYS;

/// Fails with a usage error when `new` changes a genesis-defining key of `saved`.
pub fn refuse_world_keys(
    saved: &we_world::EngineConfig,
    new: &we_world::EngineConfig,
) -> Result<(), CliError> {
    let bad = saved.world_key_changes(new);
    if bad.is_empty() {
        Ok(())
    } else {
        Err(CliError::usage(
            "config",
            format!("a saved world cannot change its genesis keys: {}", bad.join(", ")),
        ))
    }
}

/// `we run`.
pub fn cmd_run(a: &RunArgs, io: &mut Io<'_>) -> Result<Outcome, CliError> {
    let over = if a.save_every.is_some() || a.config.is_some() {
        let saved = saved_config(&a.dir)?;
        let mut c = config_from(&saved, a.config.as_deref())?;
        refuse_world_keys(&saved, &c)?;
        if let Some(n) = a.save_every {
            if n == 0 {
                return Err(CliError::usage("save_every", "--save-every must be >= 1"));
            }
            c.snapshot_every_rows = n;
        }
        Some(c)
    } else {
        None
    };
    let mut e = open_engine(open_dir(&a.dir)?, over)?;
    let target = run_target(&a.span, e.now())?;
    let quiet = a.quiet;
    let slice = a.live.then(|| Span::minutes(e.config().skip_threshold_days.max(1) * 1440));
    let mut v = run_to(&mut e, target, a.no_defer, slice, |line| {
        if quiet {
            Ok(())
        } else {
            io.line(line)
        }
    })?;
    let head = close(&mut e)?;
    v["ok"] = json!(true);
    v["head"] = json!(head);
    v["fingerprint"] = val(&e.fingerprint()?);
    Ok(Outcome::value(v))
}

/// The selector of the command line.
pub fn selector_of(w: Option<&InspectWhat>) -> Result<Selector, CliError> {
    let u = |code: &'static str| move |e: String| CliError::usage(code, e);
    Ok(match w {
        None | Some(InspectWhat::World) => Selector::World,
        Some(InspectWhat::Planet) => Selector::Planet,
        Some(InspectWhat::Sky { at }) => Selector::Sky {
            at: parse_lat_lon(at).map_err(u("at"))?,
        },
        Some(InspectWhat::Weather { at, hours }) => Selector::Weather {
            at: parse_lat_lon(at).map_err(u("at"))?,
            hours: *hours,
        },
        Some(InspectWhat::Site { id }) => Selector::Site {
            site: parse_site(id).map_err(u("site"))?,
        },
        Some(InspectWhat::Polity { id }) => Selector::Polity { polity: *id },
        Some(InspectWhat::Person { id }) => Selector::Person {
            person: parse_person(id).map_err(u("person"))?,
        },
        Some(InspectWhat::People { site }) => Selector::People {
            site: site
                .as_deref()
                .map(parse_site)
                .transpose()
                .map_err(u("site"))?,
        },
        Some(InspectWhat::Events { since, kind, limit }) => Selector::Events {
            since: *since,
            kind: kind.clone(),
            limit: *limit,
        },
        Some(InspectWhat::Gaps) => Selector::Gaps,
        Some(InspectWhat::Fingerprint) => Selector::Fingerprint,
        Some(InspectWhat::Scenes) => Selector::Scenes,
    })
}

/// `we inspect`: the god view on an in-memory copy of the save (the save is never written).
pub fn cmd_inspect(a: &InspectArgs) -> Result<Outcome, CliError> {
    let sel = selector_of(a.what.as_ref())?;
    let store = DirStore::open_read_only(&a.dir)?;
    let head = EventSeq(store.head().seq.0);
    let e = Engine::open_read_only(store, None).map_err(CliError::from)?;
    let v = inspect_upto(&e, &sel, head).map_err(|x| CliError::usage(x.code, x.detail))?;
    Ok(Outcome::value(
        json!({"ok": true, "select": sel.name(), "result": v}),
    ))
}

/// `we serve`.
pub fn cmd_serve(a: &ServeArgs, io: &mut Io<'_>) -> Result<Outcome, CliError> {
    if a.dry_run {
        let e = open_engine(fork(&a.dir)?, None)?;
        let mut s = crate::serve::Server::new(e, a.god);
        crate::serve::run(&mut s, io.input, io.out)?;
    } else {
        let e = open_engine(open_dir(&a.dir)?, None)?;
        let mut s = crate::serve::Server::new(e, a.god);
        crate::serve::run(&mut s, io.input, io.out)?;
    }
    Ok(Outcome {
        value: None,
        exit: EXIT_OK,
    })
}

/// The format number of the current snapshot. Only this field is read: a snapshot of another format
/// need not decode here. A save without a snapshot gets the error of every command that opens it.
fn snapshot_format(bytes: Option<&[u8]>) -> Result<u32, CliError> {
    #[derive(serde::Deserialize)]
    struct FormatOnly {
        format: u32,
    }
    let bytes = bytes.ok_or(LoadError::Empty)?;
    serde_json::from_slice::<FormatOnly>(bytes)
        .map(|s| s.format)
        .map_err(|e| CliError::verify("snapshot", e.to_string()))
}

/// `we verify`: chain, anchor, current and kept snapshots, checkpoints, branch targets and
/// manifest (`Record::verify`), the versions of this build, the format of the current snapshot, the
/// world file and, with `--replay`, a full open of the world on an in-memory copy. Exit 2 on any
/// problem, 3 when another build wrote the save: the problems `version` and `data` (manifest) and
/// `version_mismatch` (snapshot format). A save without a snapshot is the problem `empty`, one
/// without a readable format number `snapshot` (the texts are in `snapshot_errors`).
/// `versions.snapshot_format.match` is null when no number was compared, never true.
pub fn cmd_verify(a: &VerifyArgs) -> Result<Outcome, CliError> {
    let store = DirStore::open_read_only(&a.dir)?;
    let want = we_world::engine::versions();
    let (have, manifest_problem) = match store.manifest() {
        Ok(Some(h)) => (Some(h), None),
        Ok(None) => (None, Some("manifest_missing")),
        Err(_) => (None, Some("manifest_corrupt")),
    };
    let version_ok = have
        .as_ref()
        .is_some_and(|h| h.format == want.format && h.rng == want.rng && h.engine == want.engine);
    let data_ok = have.as_ref().is_some_and(|h| h.data == want.data);
    let mut problems: Vec<Value> = Vec::new();
    if let Some(p) = manifest_problem {
        problems.push(json!(p));
    }
    let manifest_ok = version_ok && data_ok;
    let mut format: Option<u32> = None;
    let mut snapshot_errors: Vec<CliError> = Vec::new();
    let report = match Record::open(store) {
        Ok(rec) => {
            let rep = rec.verify();
            let ro = rec.read_only_reason().map(str::to_string);
            for p in &rep.problems {
                problems.push(val(p));
            }
            // The checks of `Engine::open` before it reads a snapshot. A failed one already has its
            // problem: `version` or `data` (below), `manifest_mismatch` or `manifest_missing`, and
            // `snapshot_hash` for a snapshot that does not match its mark.
            if manifest_ok && rec.versions().is_ok() {
                if let Ok(bytes) = rec.load_snapshot() {
                    match snapshot_format(bytes.as_deref()) {
                        Ok(f) => format = Some(f),
                        Err(e) => snapshot_errors.push(e),
                    }
                }
            }
            json!({
                "ok": rep.ok,
                "rows": rep.rows,
                "first_bad": rep.first_bad.map(|s| s.0),
                "head": rec.head().seq.0,
                "save_points": rec.save_points().map(|v| v.iter().map(|s| s.0).collect::<Vec<_>>()).unwrap_or_default(),
                "read_only_reason": ro,
                "anchor_lag": rec.anchor_lag(),
            })
        }
        Err(err) => {
            problems.push(json!("open"));
            json!({"ok": false, "error": err.to_string()})
        }
    };
    let world = match (read_world_file(&a.dir), saved_seed(&a.dir)) {
        (Ok(Some(w)), Ok(seed)) => {
            let ok = w.get("seed").and_then(Value::as_u64) == seed;
            if !ok {
                problems.push(json!("world_file_seed"));
            }
            // [NEW] The genesis spec of world.json against the snapshot's. The config is only
            // reported: `run --save-every` and pending keys legitimately change it after `new`.
            let spec = crate::store::saved_spec(&a.dir)
                .ok()
                .flatten()
                .map(|s| val(&s));
            let file_spec = w
                .get("genesis")
                .cloned()
                .and_then(|g| serde_json::from_value::<GenesisSpec>(g).ok())
                .map(|s| val(&s));
            let spec_ok = spec.is_some() && spec == file_spec;
            if !spec_ok {
                problems.push(json!("world_file_genesis"));
            }
            let cfg = crate::store::saved_config(&a.dir).ok().map(|c| val(&c));
            let cfg_ok = cfg.is_some() && w.get("config") == cfg.as_ref();
            json!({"present": true, "seed_match": ok, "genesis_match": spec_ok, "config_match": cfg_ok})
        }
        (Ok(None), _) => json!({"present": false}),
        (Err(e), _) | (_, Err(e)) => {
            problems.push(json!("world_file"));
            json!({"present": true, "error": e.detail})
        }
    };
    for err in &snapshot_errors {
        problems.push(json!(err.code));
    }
    let format_match = format.map(|f| f == SNAPSHOT_FORMAT);
    // ARCHITECTURE.md 10.2: the snapshot format is not part of the manifest versions.
    if format_match == Some(false) {
        problems.push(json!("version_mismatch"));
    }
    let replay = if a.replay {
        match DirStore::open_read_only(&a.dir)
            .map_err(CliError::from)
            .and_then(|s| Engine::open_read_only(s, None).map_err(CliError::from))
        {
            Ok(e) => match e.fingerprint() {
                Ok(fp) => json!({"ok": true, "now": val(&e.now()), "fingerprint": val(&fp)}),
                Err(err) => {
                    problems.push(json!("replay"));
                    let err = CliError::from(err);
                    json!({"ok": false, "error": {"code": err.code, "detail": err.detail}})
                }
            },
            Err(err) => {
                problems.push(json!("replay"));
                json!({"ok": false, "error": {"code": err.code, "detail": err.detail}})
            }
        }
    } else {
        Value::Null
    };
    let rec_ok = report.get("ok").and_then(Value::as_bool) == Some(true);
    if have.is_some() && !version_ok {
        problems.push(json!("version"));
    }
    // ARCHITECTURE.md 10.1/10.2: the embedded-data hash is checked on load; a change is a
    // version mismatch.
    if have.is_some() && !data_ok {
        problems.push(json!("data"));
    }
    let ok = rec_ok && manifest_ok && problems.is_empty();
    let exit = if have.is_none() {
        EXIT_VERIFY
    } else if !manifest_ok || format_match == Some(false) {
        EXIT_VERSION
    } else if !ok {
        EXIT_VERIFY
    } else {
        EXIT_OK
    };
    Ok(Outcome {
        value: Some(json!({
            "ok": ok,
            "dir": a.dir.display().to_string(),
            "problems": problems,
            "record": report,
            "versions": {
                "save": have.as_ref().map(val),
                "engine": val(&want),
                "match": version_ok,
                "data_match": data_ok,
                "snapshot_format": {
                    "save": format,
                    "engine": SNAPSHOT_FORMAT,
                    "match": format_match,
                },
            },
            "snapshot_errors": snapshot_errors
                .iter()
                .map(|e| json!({"code": e.code, "detail": e.detail}))
                .collect::<Vec<_>>(),
            "world_file": world,
            "replay": replay,
        })),
        exit,
    })
}

/// `we rollback`: without `--to`, lists the save points (read-only).
pub fn cmd_rollback(a: &RollbackArgs) -> Result<Outcome, CliError> {
    let Some(to) = a.to else {
        let store = DirStore::open_read_only(&a.dir)?;
        let head = store.head().seq.0;
        let e = Engine::open_read_only(store, None).map_err(CliError::from)?;
        let sp = e.save_points()?;
        return Ok(Outcome::value(json!({
            "ok": true,
            "now": val(&e.now()),
            "head": head,
            "save_points": sp.iter().map(|s| s.0).collect::<Vec<_>>(),
        })));
    };
    let mut e = open_engine(open_dir(&a.dir)?, None)?;
    let before = e.now();
    e.rollback(EventSeq(to))?;
    let head = close(&mut e)?;
    Ok(Outcome::value(json!({
        "ok": true,
        "to": to,
        "from": val(&before),
        "now": val(&e.now()),
        "head": head,
        "fingerprint": val(&e.fingerprint()?),
    })))
}

/// `we config`.
pub fn cmd_config(a: &ConfigArgs) -> Result<Outcome, CliError> {
    let base = match &a.dir {
        Some(d) => saved_config(d)?,
        None => base_config(a.bare),
    };
    let cfg = config_from(&base, a.config.as_deref())?;
    let both = !a.pending && !a.defaults;
    let mut v = json!({"ok": true, "valid": cfg.errors().is_empty()});
    if a.defaults || both {
        v["config"] = val(&cfg);
    }
    if a.pending || both {
        v["pending"] = json!(cfg.pending());
    }
    Ok(Outcome::value(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use we_core::canon;
    use we_core::record::SnapshotWrite;
    use we_world::engine::versions;
    use we_world::EngineConfig;

    fn verify(dir: &Path) -> (i32, Value) {
        let out = cmd_verify(&VerifyArgs {
            dir: dir.to_path_buf(),
            replay: false,
        })
        .unwrap();
        (out.exit, out.value.expect("a report"))
    }

    fn commit_snapshot(dir: &Path, bytes: Vec<u8>) {
        let mut record = Record::open(open_dir(dir).unwrap()).unwrap();
        record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .unwrap();
    }

    /// A closed bare save of two people in a fresh temp directory.
    fn bare_save(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("we-cli-cmd-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let spec = GenesisSpec {
            persons: 2,
            ..Default::default()
        };
        let store = DirStore::create(&dir, &versions()).unwrap();
        let mut e = Engine::genesis(WorldSeed(5), &spec, EngineConfig::bare(), store).unwrap();
        e.close().unwrap();
        dir
    }

    /// `we new` stopped before its first snapshot leaves a store no command opens (`LoadError::Empty`):
    /// `verify` does not call it sound.
    #[test]
    fn a_save_without_a_snapshot_fails_verification() {
        let dir = std::env::temp_dir().join(format!("we-cli-cmd-{}-empty", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        drop(DirStore::create(&dir, &versions()).unwrap());
        let (exit, v) = verify(&dir);
        assert_eq!(exit, EXIT_VERIFY, "{v}");
        assert_eq!(v["ok"], false, "{v}");
        assert_eq!(v["problems"], json!(["empty"]), "{v}");
        assert_eq!(v["snapshot_errors"][0]["code"], "empty", "{v}");
        assert_eq!(
            v["versions"]["snapshot_format"],
            json!({"save": null, "engine": SNAPSHOT_FORMAT, "match": null}),
            "{v}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `snapshot_format.match` is a comparison that happened: null for a snapshot that is damaged or
    /// has no format number (exit 2), false only for a sound snapshot of another format (exit 3).
    #[test]
    fn verify_claims_a_snapshot_match_only_after_comparing() {
        let dir = bare_save("match");
        let stamp = |save: Value, matches: Value| json!({"save": save, "engine": SNAPSHOT_FORMAT, "match": matches});
        let (exit, v) = verify(&dir);
        assert_eq!((exit, &v["problems"]), (EXIT_OK, &json!([])), "{v}");
        assert_eq!(v["versions"]["snapshot_format"], stamp(json!(SNAPSHOT_FORMAT), json!(true)), "{v}");
        assert_eq!(v["snapshot_errors"], json!([]), "{v}");

        // Changed in the file alone: the bytes do not match their mark, so no number is believed.
        let path = dir.join("snapshot.json");
        let sound = std::fs::read(&path).unwrap();
        let mut snap: Value = serde_json::from_slice(&sound).unwrap();
        snap["format"] = json!(SNAPSHOT_FORMAT - 1);
        let other = canon::to_canon_bytes(&snap).unwrap();
        std::fs::write(&path, &other).unwrap();
        let (exit, v) = verify(&dir);
        assert_eq!(exit, EXIT_VERIFY, "{v}");
        assert_eq!(v["problems"], json!(["snapshot_hash"]), "{v}");
        assert_eq!(v["versions"]["snapshot_format"], stamp(Value::Null, Value::Null), "{v}");
        std::fs::write(&path, &sound).unwrap();

        // Committed with its mark: a sound save of another build.
        commit_snapshot(&dir, other);
        let (exit, v) = verify(&dir);
        assert_eq!(exit, EXIT_VERSION, "{v}");
        assert_eq!(v["problems"], json!(["version_mismatch"]), "{v}");
        assert_eq!(
            v["versions"]["snapshot_format"],
            stamp(json!(SNAPSHOT_FORMAT - 1), json!(false)),
            "{v}"
        );

        // Committed with its mark, but without a format number: nothing was compared.
        commit_snapshot(&dir, b"{}".to_vec());
        let (exit, v) = verify(&dir);
        assert_eq!(exit, EXIT_VERIFY, "{v}");
        assert_eq!(v["problems"], json!(["snapshot"]), "{v}");
        assert_eq!(v["versions"]["snapshot_format"], stamp(Value::Null, Value::Null), "{v}");
        assert_eq!(v["snapshot_errors"][0]["code"], "snapshot", "{v}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
