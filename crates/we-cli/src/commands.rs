//! The subcommands of `we` (ARCHITECTURE.md 10.3). Every command prints JSON: progress lines as
//! compact JSON lines, the final object compact or, with `--pretty`, indented.
use crate::args::{
    Cmd, ConfigArgs, InspectArgs, InspectWhat, LawsArgs, LawsWhat, NewArgs, RollbackArgs, RunArgs,
    ServeArgs, SpanArgs, VerifyArgs,
};
use crate::error::{CliError, EXIT_OK, EXIT_VERIFY, EXIT_VERSION};
use crate::inspect::{info_json, inspect_upto, Selector};
use crate::json::{
    days_span, parse_instant, parse_lat_lon, parse_person, parse_site, render, site_text, val,
    years_span,
};
use crate::store::{
    base_config, config_from, fork, genesis_from, open_dir, open_engine, read_save,
    read_unless_torn, read_world_file, saved_config, saved_snapshot, snapshot_config,
    snapshot_format, snapshot_names_generator, snapshot_seed, snapshot_spec, write_world_file,
};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::Path;
use we_contracts::genesis::GenesisSpec;
use we_contracts::laws::LawSet;
use we_contracts::matter::ContactTry;
use we_core::canon::{Hash128, Versions};
use we_core::id::{EventSeq, WorldSeed};
use we_core::record::{DirStore, EventStore, Record, VerifyProblem};
use we_core::time::{Instant, Span, MINUTES_PER_YEAR};
use we_world::engine::{MAX_RUN_YEARS, SNAPSHOT_FORMAT};
use we_world::{Engine, EngineError, LoadError, SceneFailure, StopReason};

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

/// `we new`: creates the store, runs genesis, describes the shipped book of matter to the world, commits a snapshot, writes the
/// world file. A failed genesis or a book that is refused leaves no half-made save behind (the directory is restored to its state
/// before: absent or empty).
pub fn cmd_new(a: &NewArgs) -> Result<Outcome, CliError> {
    let dir: &Path =
        a.dir.as_deref().or(a.out.as_deref()).ok_or_else(|| {
            CliError::usage("dir", "give the save directory (positional or --out)")
        })?;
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
    let told = crate::laws::matter_files(None)
        .and_then(|files| e.describe_matter(&files).map_err(CliError::from));
    if let Err(err) = told {
        drop(e);
        remove_partial(dir, existed);
        return Err(err);
    }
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
        "info": info_json(&info),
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

    /// The absolute end of a run that starts at `now`; an instant before it is refused.
    pub fn target(self, now: Instant) -> Result<Instant, CliError> {
        match self {
            RunEnd::At(t) => not_past(t, now).map(|()| t),
            RunEnd::After(d) => now
                .checked_add(d)
                .ok_or_else(|| CliError::usage("span", "the run ends beyond the clock range")),
        }
    }
}

/// Refuses a run to an instant that has passed: the clock only goes forward.
pub(crate) fn not_past(target: Instant, now: Instant) -> Result<(), CliError> {
    if target < now {
        return Err(CliError::usage(
            "past_target",
            format!("{target} is before the clock of the world, {now}"),
        ));
    }
    Ok(())
}

impl RunEnd {
    /// The end of a run that starts at `now`, refused as the engine would refuse it. A `live` run is cut into slices
    /// of its own, so the longest span of one run does not bound it.
    fn allowed(self, now: Instant, live: bool) -> Result<Instant, CliError> {
        let target = self.target(now)?;
        if !live && target.since(now).as_minutes_floor() > MAX_RUN_YEARS * MINUTES_PER_YEAR {
            return Err(EngineError::SpanTooLong {
                max_years: MAX_RUN_YEARS,
            }
            .into());
        }
        Ok(target)
    }
}

/// Names the scenes a link error stopped in the detail of an error that takes the place of the
/// result object listing them.
pub(crate) fn with_stopped_scenes(mut err: CliError, failed: &[SceneFailure]) -> CliError {
    if !failed.is_empty() {
        err.detail.push_str(&format!(
            "; scenes stopped by a link error: {}",
            val(failed)
        ));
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
        let r = if no_defer {
            e.run_until_decision(span)?
        } else {
            e.advance(span)?
        };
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
                    // The decision of one can end the wait of the next.
                    if e.waiting().contains(c) {
                        e.defer(*c)?;
                        deferred += 1;
                    }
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
            format!(
                "a saved world cannot change its genesis keys: {}",
                bad.join(", ")
            ),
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
        (c != saved).then_some(c)
    } else {
        None
    };
    if over.is_some() {
        // Opening stores the changed configuration at once, so the target is checked first. The clock of a save is
        // that of its replayed log: after a writer that did not close, the snapshot is behind it.
        let now = Engine::open_read_only(DirStore::open_read_only(&a.dir)?, None)?.now();
        end.allowed(now, a.live)?;
    }
    let mut e = open_engine(store, over)?;
    let target = end.allowed(e.now(), a.live)?;
    let quiet = a.quiet;
    let slice = a
        .live
        .then(|| Span::minutes(e.config().skip_threshold_days.max(1) * 1440));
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
/// nothing is written), all of one moment of the save (`read_save`).
pub fn cmd_inspect(a: &InspectArgs) -> Result<Outcome, CliError> {
    let sel = selector_of(a.what.as_ref())?;
    let (e, head) = read_save(&a.dir, |store| {
        let head = store.head().seq;
        Ok((Engine::open_read_only(store, None)?, head))
    })?;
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

/// What one pass over the record finds, all of it of one moment of the save.
struct RecordCheck {
    have: Option<Versions>,
    problems: Vec<Value>,
    version_ok: bool,
    data_ok: bool,
    /// Whether the fields of the current snapshot are read (see `check_record`).
    snapshot_readable: bool,
    report: Value,
    /// A snapshot file is not the one its mark names: damage, or a commit during the pass.
    torn: bool,
}

fn check_record(store: DirStore) -> RecordCheck {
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
    let mut torn = false;
    let report = match Record::open(store) {
        Ok(rec) => {
            let rep = rec.verify();
            let ro = rec.read_only_reason().map(str::to_string);
            for p in &rep.problems {
                problems.push(val(p));
            }
            // `rec.verify()` lists every error of the first check as `manifest_mismatch` or
            // `manifest_missing` and every error of the second as `snapshot_hash`.
            let loaded = rec.load_snapshot();
            snapshot_readable = rec.versions().is_ok() && manifest_ok && loaded.is_ok();
            torn = rep.problems.contains(&VerifyProblem::SnapshotHash) || loaded.is_err();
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
    RecordCheck {
        have,
        problems,
        version_ok,
        data_ok,
        snapshot_readable,
        report,
        torn,
    }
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
/// the files. It is no problem: the next writer catches it up. Neither is a writer that commits during the
/// check: the pass over the record is repeated then, and a save whose snapshot is replaced during every
/// pass is `busy` (exit 4).
pub fn cmd_verify(a: &VerifyArgs) -> Result<Outcome, CliError> {
    let RecordCheck {
        have,
        mut problems,
        version_ok,
        data_ok,
        snapshot_readable,
        report,
        torn: _,
    } = read_unless_torn(
        || DirStore::open_read_only(&a.dir).map_err(CliError::from),
        check_record,
        |c| c.torn,
    )?;
    let want = we_world::engine::versions();
    let manifest_ok = version_ok && data_ok;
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
        match read_save(&a.dir, |s| {
            Engine::open_read_only(s, None).map_err(CliError::from)
        }) {
            Ok(e) => match e.fingerprint() {
                Ok(fp) => json!({"ok": true, "now": val(&e.now()), "fingerprint": val(&fp)}),
                Err(err) => {
                    problems.push(json!("replay"));
                    replay_failed(&CliError::from(err))
                }
            },
            // Nobody knows then whether the save is sound.
            Err(err) if err.code == "busy" => return Err(err),
            // The shared mapping of `CliError` decides, as for every command that opens the world.
            Err(err) => {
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
        let (e, head) = read_save(&a.dir, |store| {
            let head = store.head().seq;
            Ok((Engine::open_read_only(store, None)?, head))
        })?;
        let sp = e.save_points()?;
        return Ok(Outcome::value(json!({
            "ok": true,
            "now": val(&e.now()),
            "head": head.0,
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
            let refuse =
                |why: String| CliError::usage("contact", format!("{}: {why}", file.display()));
            // Read from the text and not from a JSON value: a key given twice is refused.
            let text = std::fs::read_to_string(file).map_err(|e| refuse(e.to_string()))?;
            let input: ContactTry =
                we_contracts::parse(&text).map_err(|e| refuse(e.to_string()))?;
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
mod tests;
