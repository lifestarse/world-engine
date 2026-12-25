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
use we_core::record::{DirStore, EventStore, Record, StoreError};
use we_core::time::{Instant, Span};
use we_world::engine::SNAPSHOT_FORMAT;
use we_world::{Engine, SceneFailure, StopReason};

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

/// Clean exit of an engine: pending rows and a snapshot. A failure keeps the engine's own code and
/// exit (a snapshot that does not serialize is not a problem of the store).
pub fn close<S: EventStore>(e: &mut Engine<S>) -> Result<u64, CliError> {
    e.close().map(|s| s.0).map_err(CliError::from)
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

/// Names the scenes a link error stopped in the detail of an error that takes the place of the
/// result object listing them.
pub(crate) fn with_stopped_scenes(mut err: CliError, failed: &[SceneFailure]) -> CliError {
    if !failed.is_empty() {
        err.detail.push_str(&format!("; scenes stopped by a link error: {}", val(failed)));
    }
    err
}

/// Advances an engine to `target` and closes it, deferring waiting controllers to the NPC policy
/// unless `no_defer`; `progress` receives one JSON line per `advance` call. The returned object
/// sums up every call: `failed` lists each scene a link error stopped (w2 3.1). The engine reports
/// a failure once, so it is collected here whatever `progress` does with its line, and an error of
/// any step, the close included, names the scenes stopped before it.
pub fn run_to<S: EventStore>(
    e: &mut Engine<S>,
    target: Instant,
    no_defer: bool,
    slice: Option<Span>,
    progress: impl FnMut(&Value) -> Result<(), CliError>,
) -> Result<Value, CliError> {
    let mut failed: Vec<SceneFailure> = Vec::new();
    let res = advance_to(e, target, no_defer, slice, progress, &mut failed).and_then(|mut v| {
        v["ok"] = json!(true);
        v["head"] = json!(close(e)?);
        v["fingerprint"] = val(&e.fingerprint()?);
        Ok(v)
    });
    // A deferral can stop a scene too and returns no report, and neither does a call that failed:
    // what no report handed out is still with the engine.
    failed.extend(e.take_failures());
    match res {
        Ok(mut v) => {
            v["failed"] = val(&failed);
            Ok(v)
        }
        Err(err) => Err(with_stopped_scenes(err, &failed)),
    }
}

/// The loop of `run_to`: the summary without the failures, which are added to `failed` as the
/// step reports hand them out.
fn advance_to<S: EventStore>(
    e: &mut Engine<S>,
    target: Instant,
    no_defer: bool,
    slice: Option<Span>,
    mut progress: impl FnMut(&Value) -> Result<(), CliError>,
    failed: &mut Vec<SceneFailure>,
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
        failed.extend(r.failed.iter().cloned());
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
    let v = run_to(&mut e, target, a.no_defer, slice, |line| {
        if quiet {
            Ok(())
        } else {
            io.line(line)
        }
    })?;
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

/// The format number of snapshot bytes, None when they hold none. The other fields are not
/// decoded: a snapshot of another format may lay them out differently.
fn snapshot_format(bytes: &[u8]) -> Option<u32> {
    #[derive(serde::Deserialize)]
    struct Head {
        format: u32,
    }
    serde_json::from_slice::<Head>(bytes).ok().map(|h| h.format)
}

/// `we verify`: chain, anchor, current and kept snapshots, checkpoints, branch targets and
/// manifest (`Record::verify`), the versions of this build, the world file and, with
/// `--replay`, a full open of the world on an in-memory copy. Exit 2 on any problem, 3 on a
/// version mismatch: of the manifest, of the log's own manifest row or of the snapshot format,
/// each of which `Engine::open` refuses with exit 3 too.
pub fn cmd_verify(a: &VerifyArgs) -> Result<Outcome, CliError> {
    let store = DirStore::open_read_only(&a.dir)?;
    let want = we_world::engine::versions();
    let (have, manifest_problem) = match store.manifest() {
        Ok(Some(h)) => (Some(h), None),
        Ok(None) => (None, Some("manifest_missing")),
        Err(_) => (None, Some("manifest_corrupt")),
    };
    let mut version_ok = have
        .as_ref()
        .is_some_and(|h| h.format == want.format && h.rng == want.rng && h.engine == want.engine);
    let data_ok = have.as_ref().is_some_and(|h| h.data == want.data);
    let mut save_format: Option<u32> = None;
    let mut problems: Vec<Value> = Vec::new();
    if let Some(p) = manifest_problem {
        problems.push(json!(p));
    }
    let report = match Record::open(store) {
        Ok(rec) => {
            let rep = rec.verify();
            let ro = rec.read_only_reason().map(str::to_string);
            for p in &rep.problems {
                problems.push(val(p));
            }
            if matches!(rec.versions(), Err(StoreError::VersionMismatch { .. })) {
                version_ok = false;
            }
            // A snapshot that is missing, unreadable or not the marked one is in `rep.problems`.
            if let Ok(Some(bytes)) = rec.load_snapshot() {
                save_format = snapshot_format(&bytes);
                match save_format {
                    Some(f) => version_ok &= f == SNAPSHOT_FORMAT,
                    None => problems.push(json!("snapshot_format")),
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
    let mut replay_exit = EXIT_OK;
    let replay = if a.replay {
        let opened = DirStore::open_read_only(&a.dir)
            .map_err(CliError::from)
            .and_then(|s| Engine::open_read_only(s, None).map_err(CliError::from))
            .and_then(|e| {
                let fp = e.fingerprint()?;
                Ok(json!({"ok": true, "now": val(&e.now()), "fingerprint": val(&fp)}))
            });
        match opened {
            Ok(v) => v,
            Err(err) => {
                problems.push(json!("replay"));
                replay_exit = err.exit;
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
    let ok = rec_ok && version_ok && data_ok && problems.is_empty();
    let exit = if have.is_none() {
        EXIT_VERIFY
    } else if !version_ok || !data_ok || replay_exit == EXIT_VERSION {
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
                "snapshot_format": {"save": save_format, "engine": SNAPSHOT_FORMAT},
            },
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
    use crate::error::EXIT_RUNTIME;
    use crate::observe::fixture::engine_with_a_failing_scene;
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
        let c = e.attach(people[0], we_world::ControlMode::External).unwrap();
        let r = e.run_until_decision(Span::minutes(1)).unwrap();
        assert_eq!(r.stopped, StopReason::NeedDecision);
        e.defer(c).unwrap();
        // The run starts at its end: it makes no call that could report the failure.
        let target = e.now();
        let v = run_to(&mut e, target, false, None, |_| Ok(())).unwrap();
        assert_eq!((v["calls"].as_u64(), &v["failed"]), (Some(0), &json!([val(&want)])), "{v}");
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
        let err = failed_run(None, &store, |_| { break_store(&store); Ok(()) }, || ());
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
        assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "commit_failed"), "{err}");
        // The call that stops the scene cannot commit, so it returns no report.
        let store = new_store();
        let err = failed_run(None, &store, |_| Ok(()), || break_store(&store));
        assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "commit_failed"), "{err}");
    }

    /// The outcome of `we verify` without and with `--replay`.
    fn verify_both(dir: &Path) -> [Outcome; 2] {
        [false, true].map(|replay| {
            let dir = dir.to_path_buf();
            cmd_verify(&VerifyArgs { dir, replay }).unwrap()
        })
    }

    /// An intact save this build refuses for its version is exit 3, as for `run` and `inspect`,
    /// not a healthy save and not a corrupt one.
    #[test]
    fn verify_reports_every_version_mismatch_that_open_refuses() {
        let dir = std::env::temp_dir().join(format!("we-cli-verify-format-{}", std::process::id()));
        remove_partial(&dir, false);
        cmd_new(&NewArgs {
            dir: Some(dir.clone()),
            out: None,
            seed: 79,
            genesis: None,
            config: None,
            data_dir: None,
            bare: true,
            persons: Some(2),
        })
        .unwrap();
        for o in verify_both(&dir) {
            let v = o.value.unwrap();
            assert_eq!((o.exit, &v["versions"]["match"]), (EXIT_OK, &json!(true)), "{v}");
        }
        let refused = |what: &str| {
            for o in verify_both(&dir) {
                let v = o.value.unwrap();
                assert_eq!(o.exit, EXIT_VERSION, "{what}: {v}");
                assert_eq!((&v["ok"], &v["versions"]["match"]), (&json!(false), &json!(false)), "{what}: {v}");
                assert!(v["problems"].as_array().unwrap().contains(&json!("version")), "{what}: {v}");
            }
            let open = cmd_inspect(&InspectArgs { dir: dir.clone(), what: None }).unwrap_err();
            assert_eq!((open.exit, open.code), (EXIT_VERSION, "version_mismatch"), "{what}: {open}");
        };

        // The snapshot of an older format, properly marked in the log.
        let old = SNAPSHOT_FORMAT - 1;
        let rewrite = |format: Value| {
            let mut rec = Record::open(DirStore::open(&dir).unwrap()).unwrap();
            let mut snap: Value = serde_json::from_slice(&rec.load_snapshot().unwrap().unwrap()).unwrap();
            snap["format"] = format;
            let bytes = serde_json::to_vec(&snap).unwrap();
            rec.commit(Some(SnapshotWrite { bytes, keep: false })).unwrap();
        };
        rewrite(json!(old));
        refused("snapshot format");
        let v = verify_both(&dir)[0].value.clone().unwrap();
        assert_eq!(v["versions"]["snapshot_format"], json!({"save": old, "engine": SNAPSHOT_FORMAT}));
        assert_eq!(v["record"]["ok"], true, "{v}");
        // Without a readable format number the snapshot is damaged, not of another version.
        rewrite(json!("five"));
        for o in verify_both(&dir) {
            assert_eq!(o.exit, EXIT_VERIFY, "{:?}", o.value);
        }
        remove_partial(&dir, false);

        // A log of another engine version under a manifest of this one.
        let want = we_world::engine::versions();
        let mut other = want.clone();
        other.engine = "0.0.0-other".into();
        let mut rec = Record::open(DirStore::create(&dir, &other).unwrap()).unwrap();
        rec.stamp(other).unwrap();
        drop(rec);
        std::fs::write(dir.join("manifest.json"), serde_json::to_vec(&want).unwrap()).unwrap();
        refused("log versions");
        remove_partial(&dir, false);
    }

    /// A failed close keeps the engine's error code instead of a general `store`.
    #[test]
    fn a_failed_close_keeps_the_engine_error() {
        let spec = GenesisSpec {
            persons: 2,
            ..Default::default()
        };
        let mut e =
            Engine::genesis(WorldSeed(78), &spec, base_config(true), MemStore::new()).unwrap();
        close(&mut e).unwrap();
        let mut e = Engine::open_read_only(e.into_store(), None).unwrap();
        let err = close(&mut e).unwrap_err();
        assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "read_only"), "{err}");
    }
}
