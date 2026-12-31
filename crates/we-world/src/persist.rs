//! Loading, replay and rollback (ARCHITECTURE.md 10.2; w1 3.3, 3.32, 4.1).
//!
//! A save is the record: the manifest, the event rows and snapshots. Opening restores the latest
//! snapshot, re-derives the oracles from `(seed, GenesisSpec, config)`, checks them against the
//! planet record of the log and replays the logged inputs after the snapshot (controller
//! decisions, watch points, scene requests, described laws, long skips) up to the last committed instant. The
//! engine regenerates every other row itself; during replay nothing is appended.
use crate::config::EngineConfig;
use crate::described::Described;
use crate::dispatch::ActsSetup;
use crate::engine::{versions, Engine, Snapshot, SnapshotError, SNAPSHOT_FORMAT};
use crate::error::{EngineError, GenesisError, LoadError, RollbackError};
use crate::events::WorldEvent;
use crate::genesis;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_core::canon::Hash128;
use we_core::id::EventSeq;
use we_core::record::{EventStore, Record, Row, RowBody, StoreError, SEGMENT_ROWS};
use we_core::time::Epoch;
use we_cosmos::assembly::PlanetMaterialized;
use we_names::NameService;

impl<S: EventStore> Engine<S> {
    /// Opens a save. `cfg_override` replaces the stored configuration (a different configuration
    /// may make the replayed tail diverge from the original run; the planet check still applies),
    /// but it may not change a genesis-defining key (`EngineConfig::WORLD_KEYS`), nor another key so
    /// that the world is derived with another home or genesis year (`same_home`). A changed
    /// configuration is stored at once, in a snapshot committed with the `Resumed` row: rows logged
    /// from then on are replayed under the configuration they were made with, and only the tail
    /// logged before the override may diverge. The save's record and snapshot formats, engine, RNG
    /// and embedded-data versions and its names generator hash (s05 8.10) must be this build's.
    /// Appends a `Resumed` row.
    pub fn open(store: S, cfg_override: Option<EngineConfig>) -> Result<Engine<S>, LoadError> {
        Self::open_with(store, cfg_override, false)
    }

    /// Opens a save without writing to it (requests/we-cli.md 2): no `Resumed` row is appended
    /// and every later commit is refused (`StoreError::ReadOnly`), so it runs on
    /// `DirStore::open_read_only`. The world can still be inspected (and even advanced in memory).
    pub fn open_read_only(
        store: S,
        cfg_override: Option<EngineConfig>,
    ) -> Result<Engine<S>, LoadError> {
        Self::open_with(store, cfg_override, true)
    }

    fn open_with(
        store: S,
        cfg_override: Option<EngineConfig>,
        read_only: bool,
    ) -> Result<Engine<S>, LoadError> {
        let record = Record::open(store)?;
        let have = record.versions()?.ok_or(LoadError::Empty)?;
        let want = versions();
        if have.format != want.format
            || have.rng != want.rng
            || have.engine != want.engine
            || have.data != want.data
        {
            return Err(LoadError::VersionMismatch {
                save: format!("{}/{}/{}/{}", have.format, have.engine, have.rng, have.data),
                engine: format!("{}/{}/{}/{}", want.format, want.engine, want.rng, want.data),
            });
        }
        let bytes = record.load_snapshot()?.ok_or(LoadError::Empty)?;
        // Checked before anything is derived: the names generator of a build depends on neither
        // seed, spec nor configuration, and deriving a planet takes seconds.
        let snap = decode_for(&bytes, &genesis::world_names())?;
        let mark = record.last_snapshot_seq().unwrap_or(EventSeq::ZERO);
        let described = Described::of_snapshot(&record, snap.described.as_ref(), mark)?;
        if let Some(over) = &cfg_override {
            let bad = snap.cfg.world_key_changes(over);
            if !bad.is_empty() {
                return Err(LoadError::WorldKeys(bad.join(", ")));
            }
        }
        let cfg = cfg_override.unwrap_or_else(|| snap.cfg.clone());
        let reconfigured = cfg != snap.cfg;
        let acts = Arc::new(ActsSetup::standard(snap.seed).map_err(GenesisError::Acts)?);
        let derived = genesis::derive(snap.seed, &snap.spec, &cfg)?;
        let (or, _gaps) = genesis::oracles(
            snap.seed,
            &snap.spec,
            &cfg,
            &derived,
            Epoch::new(derived.start()),
        );
        // The planet of the log must be the planet this build derives (ARCHITECTURE.md 8.1).
        if let Some(model) = derived.model.as_ref() {
            match planet_record(&record)? {
                Some(rec) => model
                    .verify(&rec)
                    .map_err(|e| LoadError::Drift(e.to_string()))?,
                None => return Err(LoadError::Drift("no planet record in the log".into())),
            }
        }
        same_home(&snap, &cfg, &derived)?;
        let rosters = genesis::plan_rosters(snap.seed, snap.rosters.clone(), &or)?;
        if !rosters.contains_key(&snap.info.home_site) {
            return Err(LoadError::Snapshot(format!(
                "no roster for the home {:?}",
                snap.info.home_site
            )));
        }
        let mut e = Engine {
            cfg,
            seed: snap.seed,
            spec: snap.spec.clone(),
            derived,
            or,
            st: snap.state.clone(),
            link: Default::default(),
            scenes: BTreeMap::new(),
            sessions: BTreeMap::new(),
            scripted: BTreeMap::new(),
            watch: BTreeSet::new(),
            info: snap.info.clone(),
            next_controller: 0,
            reported_dead: BTreeSet::new(),
            ended: false,
            graphs: BTreeMap::new(),
            rosters,
            record,
            replaying: false,
            events: 0,
            rows_since_snapshot: 0,
            acts,
            read_only: false,
            links: we_links::registry::standard(),
            failures: Vec::new(),
            degraded: None,
            acts_ext: Default::default(),
            moves_seen: None,
            thrown_at: BTreeMap::new(),
            described: None,
            seen: Default::default(),
            ahead: None,
        };
        e.or.cfg = e.cfg.sim.clone();
        e.load_snapshot(snap).map_err(LoadError::Snapshot)?;
        e.described = described;
        e.or.matter = e.matter_port();
        // Only the rows after the mark of the loaded snapshot are read and replayed (T6): the
        // log before it is not read a second time. The latest mark is always on the live line
        // (a rollback appends its own after the branch row).
        let mark = e
            .record
            .last_snapshot_seq()
            .ok_or_else(|| LoadError::Snapshot("snapshot without a mark".into()))?;
        let tail = e.record.live_rows(mark.next())?;
        e.replay(&tail)?;
        if read_only {
            e.read_only = true;
            return Ok(e);
        }
        let fingerprint = e
            .fingerprint()
            .map_err(|x| LoadError::Snapshot(x.to_string()))?;
        e.emit(WorldEvent::Resumed { fingerprint });
        // The stored snapshot has the old configuration; the rows to come are made under this one.
        // The replay is over: a store that cannot take the row is no damage of the save.
        e.commit(reconfigured, false).map_err(|x| match x {
            EngineError::Store(s) => LoadError::Store(s),
            EngineError::Snapshot(m) => LoadError::Snapshot(m),
            other => LoadError::Replay(other.to_string()),
        })?;
        Ok(e)
    }

    /// Re-applies logged inputs in order and runs the clock up to each of them. A row of this
    /// crate that does not decode, or an input that no longer applies to the replayed world, is
    /// corruption of the save (or divergence of the replay) and fails the load with the row seq.
    fn replay(&mut self, rows: &[Row]) -> Result<(), LoadError> {
        self.replaying = true;
        let result = self.replay_rows(rows);
        self.replaying = false;
        result
    }

    fn replay_rows(&mut self, rows: &[Row]) -> Result<(), LoadError> {
        // Every world row, decoded; another crate's kind is not ours to read (Ok(None)).
        let mut log: Vec<(&Row, WorldEvent)> = Vec::new();
        for row in rows {
            let RowBody::Event(ev) = &row.body else {
                continue;
            };
            match ev.decode::<WorldEvent>() {
                Ok(Some(w)) => log.push((row, w)),
                Ok(None) => {}
                Err(e) => return Err(replay_error(row, e)),
            }
        }
        let regenerated = visitor_admissions(&log);
        // The live world settled after the last input: only `settle` makes scene moments ready and
        // resolves them.
        let mut settled = false;
        for (i, (row, w)) in log.iter().enumerate() {
            if !w.is_input() || regenerated.contains(&i) {
                settled |= matches!(
                    w,
                    WorldEvent::MomentReady { .. }
                        | WorldEvent::MomentResolved { .. }
                        | WorldEvent::SceneFailed { .. }
                );
                continue;
            }
            // A logged run is replayed as exactly one run (its own input below).
            if row.at > self.st.now && !matches!(w, WorldEvent::Advanced { .. }) {
                self.run(row.at, true).map_err(|e| replay_error(row, e))?;
            }
            if self.st.now != row.at && !matches!(w, WorldEvent::Advanced { .. }) {
                return Err(replay_error(
                    row,
                    format!("at {:?}, world at {:?}", row.at, self.st.now),
                ));
            }
            // An input logged inside a run follows the moments that run made ready or resolved
            // first, and the `Advanced` row that would replay them comes only at its end. Without
            // such a row the world must not settle here: `observe` and `submit` do not settle
            // before they look, so a moment that is due only now runs after them.
            if std::mem::take(&mut settled) && !matches!(w, WorldEvent::Advanced { .. }) {
                self.settle().map_err(|e| replay_error(row, e))?;
            }
            self.apply_input(w, row.seq, row.at, &log[i + 1..])
                .map_err(|e| replay_error(row, e))?;
            // The run that skipped settles right after the skip.
            settled = matches!(w, WorldEvent::LongSkip { .. });
        }
        Ok(())
    }

    /// Applies one logged input, the row `seq` of instant `at`; `after` are the world rows that follow it in
    /// the log. The error says why the input does not apply as it did when it was logged.
    fn apply_input(
        &mut self,
        w: &WorldEvent,
        seq: EventSeq,
        at: we_core::time::Instant,
        after: &[(&Row, WorldEvent)],
    ) -> Result<(), String> {
        match w {
            WorldEvent::Attached { controller, person } => {
                self.next_controller = controller.0.saturating_sub(1);
                let c = self
                    .attach(*person, crate::control::ControlMode::External)
                    .map_err(|e| format!("attach: {e}"))?;
                if c != *controller {
                    return Err(format!(
                        "attach gave controller {c:?}, the log {controller:?}"
                    ));
                }
            }
            WorldEvent::Detached { controller, .. } => {
                self.detach(*controller)
                    .map_err(|e| format!("detach: {e}"))?;
            }
            WorldEvent::Observed { controller } => {
                self.attached(*controller, "observe")?;
                // Logged only at a decision point; elsewhere looking changes nothing.
                if !self
                    .sessions
                    .get(controller)
                    .is_some_and(|s| self.needs_decision(s))
                {
                    return Err(format!(
                        "observe: controller {controller:?} has no decision to make"
                    ));
                }
                self.observe(*controller)
                    .map_err(|e| format!("observe: {e}"))?;
            }
            WorldEvent::IntentSubmitted {
                controller,
                normalized,
                issues,
                ..
            } => {
                self.attached(*controller, "intent")?;
                self.observe_session(*controller, false)
                    .map_err(|e| format!("intent: {e}"))?;
                self.apply_intent(*controller, normalized, issues);
                self.settle().map_err(|e| format!("settle: {e}"))?;
            }
            WorldEvent::Deferred { controller, .. } => {
                self.attached(*controller, "defer")?;
                self.defer_inner(*controller);
                self.settle().map_err(|e| format!("settle: {e}"))?;
            }
            WorldEvent::Waited {
                controller,
                minutes,
                ..
            } => {
                self.attached(*controller, "wait")?;
                self.wait_inner(*controller, we_core::time::Span::minutes(*minutes));
                self.settle().map_err(|e| format!("settle: {e}"))?;
            }
            WorldEvent::Autopilot { controller, on } => {
                self.set_autopilot(*controller, *on)
                    .map_err(|e| format!("autopilot: {e}"))?;
            }
            WorldEvent::Watch { site, on } => {
                // A watch row is logged only when the watch set changed.
                if !self.st.sites.contains(*site) || self.watch.contains(site) == *on {
                    return Err(format!("watch {site:?} {on} changes nothing"));
                }
                self.watch(*site, *on).map_err(|e| format!("watch: {e}"))?;
            }
            WorldEvent::LawsDescribed { files } => {
                self.describe_as(seq, files)
                    .map_err(|e| format!("describe: {e}"))?;
            }
            WorldEvent::ThingPlaced {
                site,
                id,
                thing,
                place,
                outdoors,
            } => {
                self.place_described_as(*site, id, thing, place, outdoors)
                    .map_err(|e| format!("place: {e}"))?;
            }
            WorldEvent::SceneRequested { spec } => {
                // A failed request is logged too (it may have left gaps): the replayed outcome
                // must be the logged one.
                let got = self.open_scene_inner((**spec).clone(), None);
                let logged = opened_by(at, after, |auto, _| auto.is_none());
                same_outcome("scene request", got.map(Some), logged)?;
            }
            WorldEvent::PlannedRequested { person } => {
                let got = self.open_planned_inner(*person);
                let lead = we_core::id::ActorId::Person(*person);
                let logged = opened_by(at, after, |auto, cast| {
                    auto.is_some_and(|a| a.starts_with("plan.")) && cast.first() == Some(&lead)
                });
                same_outcome("planned scene request", got, logged)?;
            }
            WorldEvent::ActorAdmitted { scene, actor, .. } => {
                let p = actor
                    .person()
                    .ok_or_else(|| format!("admitted {actor:?} is not a person"))?;
                self.admit_inner(*scene, p)
                    .map_err(|e| format!("admit: {e}"))?;
            }
            WorldEvent::AdmissionRefused { scene, person } => {
                if self.admit_inner(*scene, *person).is_ok() {
                    return Err(format!("admit: {person:?} was refused in the record"));
                }
            }
            WorldEvent::LongSkip { to, .. } => {
                self.long_skip(*to).map_err(|e| format!("long skip: {e}"))?
            }
            WorldEvent::Advanced { to } => {
                // One run, as logged; a run that moved nothing still settles the world.
                self.run(*to, true)
                    .map_err(|e| format!("run to {to:?}: {e}"))?;
                if self.st.now != *to {
                    return Err(format!("run to {to:?} stopped at {:?}", self.st.now));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Replay of a session input: the controller must be attached.
    fn attached(&self, c: we_contracts::keys::ControllerId, what: &str) -> Result<(), String> {
        if self.sessions.contains_key(&c) {
            Ok(())
        } else {
            Err(format!("{what}: controller {c:?} is not attached"))
        }
    }

    /// Returns the world to a save point (w1 3.32). The record keeps the abandoned line. The save
    /// point is checked before the record is rewound, so a refused one changes neither the record
    /// nor the in-memory world. A save point of another snapshot format or names generator is
    /// refused with the same typed errors as in `open` (ARCHITECTURE.md 10.2). The engine keeps its
    /// own configuration: if the save point has another one, a snapshot with the engine's is
    /// committed with the `RolledBack` row, or with the retry of that commit if it fails
    /// (`RollbackError::Commit`). An engine opened with `open_read_only` refuses every
    /// rollback (`StoreError::ReadOnly`): the rewind itself writes to the record.
    pub fn rollback(&mut self, to: EventSeq) -> Result<(), RollbackError> {
        if self.read_only {
            return Err(StoreError::ReadOnly("engine opened read-only".into()).into());
        }
        self.refuse_if_degraded().map_err(RollbackError::Commit)?;
        if !self.record.save_points()?.contains(&to) {
            return Err(RollbackError::NotKept(to));
        }
        let kept = self.record.kept_snapshot(to)?;
        let probe = decode_for(&kept, &self.or.names)?;
        if probe.seed != self.seed || probe.spec != self.spec {
            return Err(RollbackError::Snapshot(
                "save point of another world".into(),
            ));
        }
        let described = Described::of_snapshot(&self.record, probe.described.as_ref(), to)?;
        let reconfigured = probe.cfg != self.cfg;
        let at = self.st.now;
        // The rewind makes the bytes decoded above the current snapshot.
        self.record.rewind(to, at)?;
        self.load_snapshot(probe).map_err(RollbackError::Snapshot)?;
        self.described = described;
        self.or.matter = self.matter_port();
        // The save point has its own configuration. If the engine has another one, a snapshot is due
        // now, as if the row limit were reached: the count is reset only by a committed snapshot, so
        // the retry of a failed commit writes it too.
        self.rows_since_snapshot = if reconfigured {
            self.cfg.snapshot_every_rows
        } else {
            0
        };
        let fingerprint = self
            .fingerprint()
            .map_err(|e| RollbackError::Snapshot(e.to_string()))?;
        self.emit(WorldEvent::RolledBack { to, fingerprint });
        self.commit(false, false)
            .map(|_| ())
            .map_err(|e| RollbackError::Commit(e.to_string()))
    }
}

/// Why `decode_for` refused a snapshot; `open` and `rollback` report it as their own error.
enum SnapshotRefusal {
    /// Written under another `SNAPSHOT_FORMAT`.
    Version { save: String, engine: String },
    /// Written by another names generator (s05 8.10).
    NamesGenerator { save: Hash128, engine: Hash128 },
    /// The bytes do not decode, or the generator of `names` has no hash to compare with.
    Unreadable(String),
}

impl From<SnapshotRefusal> for LoadError {
    fn from(r: SnapshotRefusal) -> LoadError {
        match r {
            SnapshotRefusal::Version { save, engine } => {
                LoadError::VersionMismatch { save, engine }
            }
            SnapshotRefusal::NamesGenerator { save, engine } => {
                LoadError::NamesGenerator { save, engine }
            }
            SnapshotRefusal::Unreadable(m) => LoadError::Snapshot(m),
        }
    }
}

impl From<SnapshotRefusal> for RollbackError {
    fn from(r: SnapshotRefusal) -> RollbackError {
        match r {
            SnapshotRefusal::Version { save, engine } => {
                RollbackError::VersionMismatch { save, engine }
            }
            SnapshotRefusal::NamesGenerator { save, engine } => {
                RollbackError::NamesGenerator { save, engine }
            }
            SnapshotRefusal::Unreadable(m) => RollbackError::Snapshot(m),
        }
    }
}

/// Decodes a snapshot that a world running on `names` can go on from: one of this build's
/// `SNAPSHOT_FORMAT`, written by the same names generator (ARCHITECTURE.md 10.2).
///
/// The state keeps the display names already given; later ones come from the generator (s05 8.10):
/// those of newborns, with parts of their parents' names, and of residents materialised later, who
/// have no recorded parents and take at most the spouse's family name. The names of another
/// generator would not fit the stored ones, so its snapshot is refused.
fn decode_for(bytes: &[u8], names: &NameService) -> Result<Snapshot, SnapshotRefusal> {
    let snap = Snapshot::decode(bytes).map_err(|e| match e {
        SnapshotError::Format(format) => SnapshotRefusal::Version {
            save: format!("snapshot format {format}"),
            engine: format!("snapshot format {SNAPSHOT_FORMAT}"),
        },
        SnapshotError::Decode(m) => SnapshotRefusal::Unreadable(m),
    })?;
    let engine = names
        .generator_hash()
        .map_err(|e| SnapshotRefusal::Unreadable(e.to_string()))?;
    if snap.names_generator != engine {
        return Err(SnapshotRefusal::NamesGenerator {
            save: snap.names_generator,
            engine,
        });
    }
    Ok(snap)
}

/// The home and the genesis year derived under `cfg` must be those the world was created with: the
/// state, the weather epoch and the resident rosters all hang on them. Genesis picks the home (and
/// so the year it settles on) by living reference bodies through the local weather under
/// `cfg.sim` (`we_sim::daily::lived_days`), which is not a genesis-defining key as a whole: an
/// override of it is refused only when it moves the home or the year. Under the saved `sim` a
/// difference is drift of the build.
fn same_home(
    snap: &Snapshot,
    cfg: &EngineConfig,
    derived: &genesis::Derived,
) -> Result<(), LoadError> {
    let site = genesis::home_site(derived);
    let info = &snap.info;
    if site == info.home_site && derived.year == info.year {
        return Ok(());
    }
    let moved = format!(
        "home {:?} of year {} in the save, {site:?} of year {} derived",
        info.home_site, info.year, derived.year
    );
    Err(if cfg.sim == snap.cfg.sim {
        LoadError::Drift(moved)
    } else {
        LoadError::WorldKeys(format!("sim ({moved})"))
    })
}

/// The planet record of a log: the first `PlanetMaterialized` row of the live line. Genesis
/// writes it among the first rows, so the scan stops after the first segment instead of reading
/// the whole log. A planet row that does not decode is drift, not "no record".
fn planet_record<S: EventStore>(
    record: &Record<S>,
) -> Result<Option<PlanetMaterialized>, LoadError> {
    let head = record.head().seq;
    let mut from = EventSeq(1);
    while from <= head {
        let to = EventSeq((from.0 + SEGMENT_ROWS - 1).min(head.0));
        for row in record.rows(from, to)? {
            if !record.on_line(row.seq)? {
                continue;
            }
            if let RowBody::Event(ev) = &row.body {
                if let Some(rec) = ev.decode::<PlanetMaterialized>().map_err(|x| {
                    LoadError::Drift(format!("planet record row {}: {x}", row.seq.0))
                })? {
                    return Ok(Some(rec));
                }
            }
        }
        from = to.next();
    }
    Ok(None)
}

impl WorldEvent {
    /// Inputs: what replay re-applies. Everything else is regenerated by the engine: an animal comes into a scene by
    /// the run of the world itself.
    pub fn is_input(&self) -> bool {
        matches!(
            self,
            WorldEvent::Attached { .. }
                | WorldEvent::Detached { .. }
                | WorldEvent::IntentSubmitted { .. }
                | WorldEvent::Observed { .. }
                | WorldEvent::Deferred { .. }
                | WorldEvent::Waited { .. }
                | WorldEvent::Autopilot { .. }
                | WorldEvent::Watch { .. }
                | WorldEvent::LawsDescribed { .. }
                | WorldEvent::ThingPlaced { .. }
                | WorldEvent::SceneRequested { .. }
                | WorldEvent::PlannedRequested { .. }
                | WorldEvent::ActorAdmitted {
                    actor: we_core::id::ActorId::Person(_),
                    ..
                }
                | WorldEvent::AdmissionRefused { .. }
                | WorldEvent::LongSkip { .. }
                | WorldEvent::Advanced { .. }
        )
    }
}

/// A replay failure at `row`.
fn replay_error(row: &Row, e: impl std::fmt::Display) -> LoadError {
    LoadError::Replay(format!("row {}: {e}", row.seq.0))
}

/// Indices (in `log`) of admissions made by the visitor upkeep: each is followed, at the same
/// instant, by the `Visitor` "in" row of the same scene and actor. They are regenerated by the
/// replayed run, not inputs (only [`Engine::admit`] calls are).
fn visitor_admissions(log: &[(&Row, WorldEvent)]) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for (j, (row, w)) in log.iter().enumerate() {
        let WorldEvent::Visitor {
            scene,
            actor,
            state,
            ..
        } = w
        else {
            continue;
        };
        if state != "in" {
            continue;
        }
        let found = log[..j].iter().rposition(|(r, x)| {
            r.at == row.at
                && matches!(x, WorldEvent::ActorAdmitted { scene: s, actor: a, .. } if s == scene && a == actor)
        });
        if let Some(i) = found {
            out.insert(i);
        }
    }
    out
}

/// The scene a logged request of instant `at` opened: the first matching `SceneOpened` among
/// the rows of that instant before the next input. None when the request opened nothing.
fn opened_by(
    at: we_core::time::Instant,
    after: &[(&Row, WorldEvent)],
    want: impl Fn(Option<&str>, &[we_core::id::ActorId]) -> bool,
) -> Option<we_core::id::SceneId> {
    after
        .iter()
        .take_while(|(r, w)| r.at == at && !w.is_input())
        .find_map(|(_, w)| match w {
            WorldEvent::SceneOpened {
                scene, auto, cast, ..
            } if want(auto.as_deref(), cast) => Some(*scene),
            _ => None,
        })
}

/// Compares the replayed outcome of a scene request with the logged one.
fn same_outcome(
    what: &str,
    got: Result<Option<we_core::id::SceneId>, crate::error::SceneError>,
    logged: Option<we_core::id::SceneId>,
) -> Result<(), String> {
    match (got, logged) {
        (Ok(Some(a)), Some(b)) if a == b => Ok(()),
        (Ok(None), None) | (Err(_), None) => Ok(()),
        (Ok(a), b) => Err(format!("{what} opened {a:?} on replay, the log {b:?}")),
        (Err(e), Some(b)) => Err(format!(
            "{what} failed on replay ({e}), the log opened {b:?}"
        )),
    }
}

#[cfg(test)]
mod damaged_snapshot_tests {
    use super::*;
    use we_contracts::genesis::GenesisSpec;
    use we_core::canon;
    use we_core::id::WorldSeed;
    use we_core::record::{MemStore, SnapshotWrite};

    /// A snapshot of this build's format that does not decode is a damaged save, not a version
    /// mismatch. (Snapshots of another format: the tests of `engine`, on open and on rollback.)
    #[test]
    fn an_undecodable_snapshot_of_this_format_is_damaged() {
        let mut spec: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
        spec.persons = 2;
        let mut e = Engine::genesis(WorldSeed(9), &spec, EngineConfig::bare(), MemStore::new())
            .expect("bare genesis");
        let bytes = e.snapshot_bytes().expect("a fresh world serializes");
        let mut snap: serde_json::Value = canon::from_json_bytes(&bytes).expect("snapshot json");
        assert_eq!(snap["format"], SNAPSHOT_FORMAT);
        snap.as_object_mut()
            .expect("a snapshot is an object")
            .remove("state")
            .expect("a snapshot has a state");
        let bytes = canon::to_canon_bytes(&snap).expect("canonical");
        e.record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .expect("the store takes any bytes");
        match Engine::open(e.into_store(), None) {
            Err(LoadError::Snapshot(m)) => assert!(m.contains("state"), "{m}"),
            Err(other) => panic!("expected a damaged snapshot, got {other:?}"),
            Ok(_) => panic!("a snapshot without a state was opened"),
        }
    }
}

#[cfg(test)]
mod decision_replay_tests;

#[cfg(test)]
mod tests;
