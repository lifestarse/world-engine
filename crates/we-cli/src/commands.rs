//! The subcommands of `we` (ARCHITECTURE.md 10.3). Every command prints JSON: progress lines as
//! compact JSON lines, the final object compact or, with `--pretty`, indented.
use crate::args::{
    Cmd, ConfigArgs, InspectArgs, InspectWhat, LawsArgs, LawsWhat, NewArgs, RollbackArgs, RunArgs,
    ServeArgs, SpanArgs, VerifyArgs,
};
use crate::error::{CliError, EXIT_OK, EXIT_VERIFY, EXIT_VERSION};
use crate::inspect::{inspect_upto, Selector};
use crate::json::{
    days_span, parse_instant, parse_lat_lon, parse_person, parse_site, render, site_text, val,
    years_span,
};
use crate::store::{
    base_config, config_from, fork, genesis_from, open_dir, open_engine, read_world_file,
    saved_config, saved_snapshot, snapshot_config, snapshot_format, snapshot_names_generator,
    snapshot_seed, snapshot_spec, write_world_file,
};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::Path;
use we_contracts::genesis::GenesisSpec;
use we_contracts::laws::LawSet;
use we_contracts::matter::ContactTry;
use we_core::canon::Hash128;
use we_core::id::{EventSeq, WorldSeed};
use we_core::record::{DirStore, EventStore, Record};
use we_core::time::{Instant, Span};
use we_world::engine::SNAPSHOT_FORMAT;
use we_world::{Engine, LoadError, SceneFailure, StopReason};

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
        Cmd::Laws(a) => cmd_laws(a),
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
    let anchor_lag = e.record().anchor_lag();
    write_world_file(dir, a.seed, &spec, &cfg)?;
    let info = e.info().clone();
    Ok(Outcome::value(json!({
        "ok": true,
        "dir": dir.display().to_string(),
        "seed": a.seed,
        "now": val(&e.now()),
        "head": head,
        "anchor_lag": anchor_lag,
        "fingerprint": val(&e.fingerprint()?),
        "genesis": val(&cfg.genesis),
        "home_site": site_text(info.home_site),
        "info": val(&info),
        "persons": e.god().state().people.len(),
        "data_dir": data,
    })))
}

/// Where a run ends, as the command line says it: checked without the world, whose clock only
/// `RunEnd::target` needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RunEnd {
    After(Span),
    At(Instant),
}

impl RunEnd {
    pub fn parse(span: &SpanArgs) -> Result<RunEnd, CliError> {
        let usage = |e: String| CliError::usage("span", e);
        if let Some(d) = span.days {
            days_span(d).map(RunEnd::After).map_err(usage)
        } else if let Some(y) = span.years {
            years_span(y).map(RunEnd::After).map_err(usage)
        } else if let Some(m) = span.minutes {
            if m < 0 {
                return Err(CliError::usage("span", "--minutes must be >= 0"));
            }
            Ok(RunEnd::After(Span::minutes(m)))
        } else if let Some(u) = &span.until {
            parse_instant(u).map(RunEnd::At).map_err(usage)
        } else {
            Err(CliError::usage(
                "span",
                "give one of --days, --years, --minutes, --until",
            ))
        }
    }

    /// The absolute end of a run that starts at `now`.
    pub fn target(self, now: Instant) -> Result<Instant, CliError> {
        match self {
            RunEnd::At(t) => Ok(t),
            RunEnd::After(d) => now
                .checked_add(d)
                .ok_or_else(|| CliError::usage("span", "the run ends beyond the clock range")),
        }
    }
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
/// any step, the close included, names the scenes stopped before it. `anchor_lag` says what the last
/// commit, that of the close, could not finish after its rows were durable (null: nothing).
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
        v["anchor_lag"] = json!(e.record().anchor_lag());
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
    // Before the save is touched: opening the engine stores a changed configuration at once, so a
    // refused command must be refused before that.
    let end = RunEnd::parse(&a.span)?;
    // Opened next: the saved configuration is read under the writer lock, after an interrupted
    // commit was finished, so it is the one the engine opens with.
    let store = open_dir(&a.dir)?;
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
    let mut e = open_engine(store, over)?;
    let target = end.target(e.now())?;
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

/// `we inspect`: the god view of the save itself, opened read-only (`Engine::open_read_only`;
/// nothing is written).
pub fn cmd_inspect(a: &InspectArgs) -> Result<Outcome, CliError> {
    let sel = selector_of(a.what.as_ref())?;
    let store = DirStore::open_read_only(&a.dir)?;
    let head = EventSeq(store.head().seq.0);
    let e = Engine::open_read_only(store, None).map_err(CliError::from)?;
    let v = inspect_upto(&e, &sel, head)?;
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

/// What `we verify` reads from the current snapshot without opening the world. A value that was not
/// read is None; `errors` says why, except for a snapshot of another format, whose other fields need
/// not decode here and are not read.
#[derive(Default)]
struct SnapshotFacts {
    format: Option<u32>,
    names: Option<Hash128>,
    seed: Option<u64>,
    spec: Option<Value>,
    cfg: Option<Value>,
    errors: Vec<CliError>,
}

impl SnapshotFacts {
    fn read(snap: Result<Option<Value>, CliError>) -> SnapshotFacts {
        let mut facts = SnapshotFacts::default();
        // A save without a snapshot gets the error of every command that opens the world.
        let snap = snap.and_then(|s| s.ok_or_else(|| LoadError::Empty.into()));
        let Some(snap) = facts.keep(snap) else {
            return facts;
        };
        facts.format = facts.keep(snapshot_format(&snap));
        if facts.format == Some(SNAPSHOT_FORMAT) {
            facts.names = facts.keep(snapshot_names_generator(&snap));
            facts.seed = facts.keep(snapshot_seed(&snap));
            facts.spec = facts.keep(snapshot_spec(&snap)).map(|s| val(&s));
            facts.cfg = facts.keep(snapshot_config(&snap)).map(|c| val(&c));
        }
        facts
    }

    /// The value, or None with its error kept.
    fn keep<T>(&mut self, r: Result<T, CliError>) -> Option<T> {
        r.map_err(|e| self.errors.push(e)).ok()
    }
}

/// The report of a refused or failed replay.
fn replay_failed(e: &CliError) -> Value {
    json!({"ok": false, "error": {"code": e.code, "detail": e.detail}})
}

/// `we verify`: chain, anchor, current and kept snapshots, checkpoints, branch targets and
/// manifest (`Record::verify`), the versions of this build, the format and the names generator (s05
/// 8.10) of the current snapshot, the world file and, with `--replay`, a full read-only open of the
/// world. Exit 2 on any problem, 3 when another build wrote the save: the problems `version` and
/// `data` (manifest), `version_mismatch` (snapshot format) and `names_generator`. A save without a
/// snapshot is the problem `empty`, one whose fields do not decode `snapshot` (the texts are in
/// `snapshot_errors`); the snapshot of a save with the problem `version` or `data` is not decoded,
/// so it has neither. A `match` that could not be compared is null, never true. `record.anchor_lag` is
/// what the last commit left undone (an anchor behind the head, a snapshot not renamed yet), read from
/// the files. It is no problem: the next writer catches it up.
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
    // Whether the fields of the current snapshot are read. The checks are those of `Engine::open`
    // before it decodes a snapshot: the log and manifest.json agree on the build that wrote the
    // save, that build is this one (`manifest_ok`; the fields of another build need not decode
    // here), and the snapshot is the one the log names.
    let mut snapshot_readable = false;
    let report = match Record::open(store) {
        Ok(rec) => {
            let rep = rec.verify();
            let ro = rec.read_only_reason().map(str::to_string);
            for p in &rep.problems {
                problems.push(val(p));
            }
            // `rec.verify()` lists every error of the first check as `manifest_mismatch` or
            // `manifest_missing` and every error of the second as `snapshot_hash`.
            snapshot_readable =
                rec.versions().is_ok() && manifest_ok && rec.load_snapshot().is_ok();
            // An error here is the problem `kept_missing` of `rec.verify()`.
            let save_points = match rec.save_points() {
                Ok(v) => json!(v.iter().map(|s| s.0).collect::<Vec<_>>()),
                Err(x) => json!({"error": x.to_string()}),
            };
            json!({
                "ok": rep.ok,
                "rows": rep.rows,
                "first_bad": rep.first_bad.map(|s| s.0),
                "head": rec.head().seq.0,
                "save_points": save_points,
                "read_only_reason": ro,
                "anchor_lag": rec.anchor_lag(),
            })
        }
        Err(err) => {
            problems.push(json!("open"));
            json!({"ok": false, "error": err.to_string()})
        }
    };
    // Fields that are not read are not reported either, whatever format number or hash the snapshot
    // shows: the save already has its problem above (`manifest_mismatch`, `manifest_missing`,
    // `snapshot_hash` or `open`) or gets it below (`version` or `data`).
    let facts = if snapshot_readable {
        SnapshotFacts::read(saved_snapshot(&a.dir))
    } else {
        SnapshotFacts::default()
    };
    for err in &facts.errors {
        let code = json!(err.code);
        if !problems.contains(&code) {
            problems.push(code);
        }
    }
    let format_match = facts.format.map(|f| f == SNAPSHOT_FORMAT);
    let want_names = we_world::engine::names_generator()?;
    let names_match = facts.names.map(|h| h == want_names);
    // A stamp that was not read is no version mismatch: it has its own problem above.
    let format_ok = format_match != Some(false);
    let names_ok = names_match != Some(false);
    let world = match read_world_file(&a.dir) {
        Ok(None) => json!({"present": false}),
        Ok(Some(w)) => {
            // Only what the snapshot gave is compared: a snapshot that is damaged, missing or of
            // another build or format is no problem of world.json.
            let seed_match = facts
                .seed
                .map(|s| w.get("seed").and_then(Value::as_u64) == Some(s));
            if seed_match == Some(false) {
                problems.push(json!("world_file_seed"));
            }
            // [NEW] The genesis spec of world.json against the snapshot's. The config is only
            // reported: `run --save-every` and pending keys legitimately change it after `new`.
            let file_spec = w
                .get("genesis")
                .cloned()
                .and_then(|g| serde_json::from_value::<GenesisSpec>(g).ok())
                .map(|s| val(&s));
            let genesis_match = facts.spec.as_ref().map(|s| file_spec.as_ref() == Some(s));
            if genesis_match == Some(false) {
                problems.push(json!("world_file_genesis"));
            }
            let config_match = facts.cfg.as_ref().map(|c| w.get("config") == Some(c));
            json!({
                "present": true,
                "seed_match": seed_match,
                "genesis_match": genesis_match,
                "config_match": config_match,
            })
        }
        Err(e) => {
            problems.push(json!("world_file"));
            json!({"present": true, "error": e.detail})
        }
    };
    let mut replay_version_ok = true;
    let replay = if a.replay {
        match DirStore::open_read_only(&a.dir)
            .map_err(LoadError::from)
            .and_then(|s| Engine::open_read_only(s, None))
        {
            Ok(e) => match e.fingerprint() {
                Ok(fp) => json!({"ok": true, "now": val(&e.now()), "fingerprint": val(&fp)}),
                Err(err) => {
                    problems.push(json!("replay"));
                    replay_failed(&CliError::from(err))
                }
            },
            // The shared mapping of `CliError` decides, as for every command that opens the world.
            Err(err) => {
                let err = CliError::from(err);
                if err.exit == EXIT_VERSION {
                    // Another build wrote the save: not a verification failure. It repeats the
                    // problem "version", "data", "version_mismatch" or "names_generator" reported
                    // below, and is listed here only if none of them is.
                    replay_version_ok = false;
                    if manifest_ok && format_ok && names_ok {
                        problems.push(json!(err.code));
                    }
                } else {
                    problems.push(json!("replay"));
                }
                replay_failed(&err)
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
    // ARCHITECTURE.md 10.2: the two stamps of the snapshot are not part of the manifest versions.
    if !format_ok {
        problems.push(json!("version_mismatch"));
    }
    if !names_ok {
        problems.push(json!("names_generator"));
    }
    let ok = rec_ok && manifest_ok && problems.is_empty();
    let exit = if have.is_none() {
        EXIT_VERIFY
    } else if !manifest_ok || !format_ok || !names_ok || !replay_version_ok {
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
                    "save": facts.format,
                    "engine": SNAPSHOT_FORMAT,
                    "match": format_match,
                },
                "names_generator": {
                    "save": facts.names.as_ref().map(val),
                    "engine": val(&want_names),
                    "match": names_match,
                },
            },
            "snapshot_errors": facts
                .errors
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
        "anchor_lag": e.record().anchor_lag(),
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

/// `we laws try`: what happens when the two things of the file meet, by the ordinary laws. A file that
/// is not a valid `ContactTry`, names an unknown material or gives no finite answer is a usage error; a
/// number that the laws lack is part of the answer. `we laws check` and `we laws calc` are in [`crate::laws`],
/// `we laws run` and `we laws why` in [`crate::laws_run`].
pub fn cmd_laws(a: &LawsArgs) -> Result<Outcome, CliError> {
    match &a.what {
        LawsWhat::Try { file } => {
            let refuse = |why: String| {
                CliError::usage("contact", format!("{}: {why}", file.display()))
            };
            // Read from the text and not from a JSON value: a key given twice is refused.
            let text = std::fs::read_to_string(file).map_err(|e| refuse(e.to_string()))?;
            let input: ContactTry = we_contracts::parse(&text).map_err(|e| refuse(e.to_string()))?;
            let out = we_world::laws::try_contact(&LawSet::default(), &input)
                .map_err(|e| refuse(e.to_string()))?;
            Ok(Outcome::value(
                json!({"ok": true, "laws": "ordinary", "result": val(&out)}),
            ))
        }
        LawsWhat::Check {
            files,
            alone,
            laws_dir,
        } => crate::laws::check(files, *alone, laws_dir.as_deref()),
        LawsWhat::Calc {
            id,
            given,
            laws_dir,
        } => crate::laws::calc(id, given, laws_dir.as_deref()),
        LawsWhat::Run {
            file,
            span,
            at,
            seen_from,
            laws_dir,
        } => crate::laws_run::run(file, span, at, seen_from, laws_dir.as_deref()),
        LawsWhat::Why {
            thing,
            law,
            file,
            laws_dir,
        } => crate::laws_run::why(thing, law, file.as_deref(), laws_dir.as_deref()),
    }
}

#[cfg(test)]
mod tests {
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
            assert_eq!((&names["save"], &names["match"]), (&Value::Null, &Value::Null), "{v}");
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
        let older = std::env::temp_dir()
            .join(format!("we-cli-cmd-{}-manifest-older", std::process::id()));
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
            ("another format", Some(("format", json!(SNAPSHOT_FORMAT - 1)))),
            ("another names generator", Some(("names_generator", json!("5a".repeat(16))))),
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
                assert_eq!((&stamp["save"], &stamp["match"]), (&Value::Null, &Value::Null), "{case}: {v}");
            }
            let (exit, v) = verify(&older, true);
            assert_eq!(exit, EXIT_VERIFY, "{case}: {v}");
            assert_eq!(v["problems"], json!(["manifest_mismatch", "replay"]), "{case}: {v}");
            assert_eq!(v["replay"]["error"]["code"], "manifest_mismatch", "{case}: {v}");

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
                assert_eq!((e.exit, e.code), (EXIT_VERIFY, "manifest_mismatch"), "{case}, {name}: {e}");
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
        let other = std::env::temp_dir()
            .join(format!("we-cli-cmd-{}-other-build", std::process::id()));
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
                    assert_eq!((&stamp["save"], &stamp["match"]), (&Value::Null, &Value::Null), "{v}");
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
            assert_eq!((&stamp["save"], &stamp["match"]), (&Value::Null, &Value::Null), "{v}");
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
                    Some(h) => snap.insert("names_generator".into(), json!(h)).unwrap_or_default(),
                };
            });
            let (exit, v) = verify(&dir, false);
            assert_eq!(exit, EXIT_VERIFY, "{hash:?}: {v}");
            assert_eq!(v["problems"], json!(["snapshot"]), "{hash:?}: {v}");
            let names = &v["versions"]["names_generator"];
            assert_eq!((&names["save"], &names["match"]), (&Value::Null, &Value::Null), "{v}");
            let detail = v["snapshot_errors"][0]["detail"].as_str().expect("a detail");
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
        let detail = v["snapshot_errors"][0]["detail"].as_str().expect("a detail");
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
                .commit(Some(SnapshotWrite { bytes: current.clone(), keep: false }))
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
            assert!(record.load_snapshot().unwrap() == Some(current), "{key}: the current snapshot is kept");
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
            assert_eq!((err.exit, err.code), (EXIT_USAGE, "span"), "{:?}: {err}", args.span);
            assert_eq!(saved_config(&dir).unwrap(), saved, "{:?}", args.span);
            assert_eq!(head(), before, "{:?}", args.span);
        }
        // With a good span the same changes are stored.
        args.span = span(None, None, Some(1), None);
        cmd_run(&args, &mut io).unwrap();
        let cfg = saved_config(&dir).unwrap();
        assert_eq!((cfg.snapshot_every_rows, cfg.skip_threshold_days), (every, days));
        let _ = std::fs::remove_file(&file);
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
        let to = record.commit(Some(SnapshotWrite { bytes, keep: true })).unwrap().seq.0;
        drop(record);
        let run = || {
            let (mut input, mut out) = (std::io::empty(), Vec::<u8>::new());
            let mut io = Io {
                input: &mut input,
                out: &mut out,
                pretty: false,
            };
            cmd_run(&run_args(&dir, 1, None), &mut io).unwrap().value.expect("a summary")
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
        assert_eq!(lag, format!("anchor at row {to}, head at row {head}"), "{v}");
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
        let mut e =
            Engine::genesis(WorldSeed(78), &spec, base_config(true), MemStore::new()).unwrap();
        close(&mut e).unwrap();
        let mut e = Engine::open_read_only(e.into_store(), None).unwrap();
        let err = close(&mut e).unwrap_err();
        assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "read_only"), "{err}");
    }
}
