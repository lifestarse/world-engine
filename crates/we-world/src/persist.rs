//! Loading, replay and rollback (ARCHITECTURE.md 10.2; w1 3.3, 3.32, 4.1).
//!
//! A save is the record: the manifest, the event rows and snapshots. Opening restores the latest
//! snapshot, re-derives the oracles from `(seed, GenesisSpec, config)`, checks them against the
//! planet record of the log and replays the logged inputs after the snapshot (controller
//! decisions, watch points, scene requests, long skips) up to the last committed instant. The
//! engine regenerates every other row itself; during replay nothing is appended.
use crate::config::EngineConfig;
use crate::dispatch::ActsSetup;
use crate::engine::{versions, Engine, Snapshot, SnapshotError, SNAPSHOT_FORMAT};
use crate::error::{GenesisError, LoadError, RollbackError};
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
    pub fn open_read_only(store: S, cfg_override: Option<EngineConfig>) -> Result<Engine<S>, LoadError> {
        Self::open_with(store, cfg_override, true)
    }

    fn open_with(store: S, cfg_override: Option<EngineConfig>, read_only: bool) -> Result<Engine<S>, LoadError> {
        let record = Record::open(store)?;
        let have = record.versions()?.ok_or(LoadError::Empty)?;
        let want = versions();
        if have.format != want.format || have.rng != want.rng || have.engine != want.engine || have.data != want.data {
            return Err(LoadError::VersionMismatch {
                save: format!("{}/{}/{}/{}", have.format, have.engine, have.rng, have.data),
                engine: format!("{}/{}/{}/{}", want.format, want.engine, want.rng, want.data),
            });
        }
        let bytes = record.load_snapshot()?.ok_or(LoadError::Empty)?;
        // Checked before anything is derived: the names generator of a build depends on neither
        // seed, spec nor configuration, and deriving a planet takes seconds.
        let snap = decode_for(&bytes, &genesis::world_names())?;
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
        let roster = genesis::roster(snap.seed, &snap.spec, &cfg, &derived, &snap.state)?;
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
            roster,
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
        };
        e.or.cfg = e.cfg.sim.clone();
        e.load_snapshot(snap).map_err(LoadError::Snapshot)?;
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
        e.commit(reconfigured, false)
            .map_err(|x| LoadError::Replay(x.to_string()))?;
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
        for (i, (row, w)) in log.iter().enumerate() {
            if !w.is_input() || regenerated.contains(&i) {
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
            self.apply_input(w, row.at, &log[i + 1..])
                .map_err(|e| replay_error(row, e))?;
        }
        Ok(())
    }

    /// Applies one logged input of instant `at`; `after` are the world rows that follow it in
    /// the log. The error says why the input does not apply as it did when it was logged.
    fn apply_input(
        &mut self,
        w: &WorldEvent,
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
                    return Err(format!("attach gave controller {c:?}, the log {controller:?}"));
                }
            }
            WorldEvent::Detached {
                controller,
                died: false,
                ..
            } => {
                self.detach(*controller).map_err(|e| format!("detach: {e}"))?;
            }
            WorldEvent::IntentSubmitted {
                controller,
                normalized,
                issues,
                ..
            } => {
                self.observe(*controller)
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
                self.admit(*scene, p).map_err(|e| format!("admit: {e}"))?;
            }
            WorldEvent::LongSkip { to, .. } => self
                .long_skip(*to)
                .map_err(|e| format!("long skip: {e}"))?,
            WorldEvent::Advanced { to } => {
                // One run, as logged; a run that moved nothing still settles the world.
                self.run(*to, true).map_err(|e| format!("run to {to:?}: {e}"))?;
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
            return Err(RollbackError::Snapshot("save point of another world".into()));
        }
        let reconfigured = probe.cfg != self.cfg;
        let at = self.st.now;
        // The rewind makes the bytes decoded above the current snapshot.
        self.record.rewind(to, at)?;
        self.load_snapshot(probe).map_err(RollbackError::Snapshot)?;
        // The save point has its own configuration. If the engine has another one, a snapshot is due
        // now, as if the row limit were reached: the count is reset only by a committed snapshot, so
        // the retry of a failed commit writes it too.
        self.rows_since_snapshot = if reconfigured { self.cfg.snapshot_every_rows } else { 0 };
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
            SnapshotRefusal::Version { save, engine } => LoadError::VersionMismatch { save, engine },
            SnapshotRefusal::NamesGenerator { save, engine } => LoadError::NamesGenerator { save, engine },
            SnapshotRefusal::Unreadable(m) => LoadError::Snapshot(m),
        }
    }
}

impl From<SnapshotRefusal> for RollbackError {
    fn from(r: SnapshotRefusal) -> RollbackError {
        match r {
            SnapshotRefusal::Version { save, engine } => RollbackError::VersionMismatch { save, engine },
            SnapshotRefusal::NamesGenerator { save, engine } => RollbackError::NamesGenerator { save, engine },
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
        return Err(SnapshotRefusal::NamesGenerator { save: snap.names_generator, engine });
    }
    Ok(snap)
}

/// The home and the genesis year derived under `cfg` must be those the world was created with: the
/// state, the weather epoch and the resident roster all hang on them. Genesis picks the home (and
/// so the year it settles on) by living reference bodies through the local weather under
/// `cfg.sim` (`we_sim::daily::livable`), which is not a genesis-defining key as a whole: an
/// override of it is refused only when it moves the home or the year. Under the saved `sim` a
/// difference is drift of the build.
fn same_home(snap: &Snapshot, cfg: &EngineConfig, derived: &genesis::Derived) -> Result<(), LoadError> {
    let (site, _) = genesis::home_place(&snap.spec, derived)?;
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
fn planet_record<S: EventStore>(record: &Record<S>) -> Result<Option<PlanetMaterialized>, LoadError> {
    let head = record.head().seq;
    let mut from = EventSeq(1);
    while from <= head {
        let to = EventSeq((from.0 + SEGMENT_ROWS - 1).min(head.0));
        for row in record.rows(from, to)? {
            if !record.on_line(row.seq)? {
                continue;
            }
            if let RowBody::Event(ev) = &row.body {
                if let Some(rec) = ev
                    .decode::<PlanetMaterialized>()
                    .map_err(|x| LoadError::Drift(format!("planet record row {}: {x}", row.seq.0)))?
                {
                    return Ok(Some(rec));
                }
            }
        }
        from = to.next();
    }
    Ok(None)
}

impl WorldEvent {
    /// Inputs: what replay re-applies. Everything else is regenerated by the engine.
    pub fn is_input(&self) -> bool {
        matches!(
            self,
            WorldEvent::Attached { .. }
                | WorldEvent::Detached { died: false, .. }
                | WorldEvent::IntentSubmitted { .. }
                | WorldEvent::Deferred { .. }
                | WorldEvent::Waited { .. }
                | WorldEvent::Autopilot { .. }
                | WorldEvent::Watch { .. }
                | WorldEvent::SceneRequested { .. }
                | WorldEvent::PlannedRequested { .. }
                | WorldEvent::ActorAdmitted { .. }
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
            scene, actor, state, ..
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
        (Err(e), Some(b)) => Err(format!("{what} failed on replay ({e}), the log opened {b:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::genesis::GenesisSpec;
    use we_core::canon::{self, Versions};
    use we_core::id::WorldSeed;
    use we_core::record::{Head, MemStore, SnapshotWrite};
    use we_core::time::Span;

    fn bare(seed: u64) -> Engine<MemStore> {
        let mut s: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
        s.persons = 4;
        Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new()).expect("bare genesis")
    }

    /// Rolls back to `to`, which must be refused before anything is written: the record head, the
    /// pending rows and the in-memory world stay as they were.
    fn refused_rollback(e: &mut Engine<MemStore>, to: EventSeq) -> RollbackError {
        let (head, pending) = (e.record.head(), e.record.pending());
        let fp = e.fingerprint().expect("fingerprint");
        let err = e.rollback(to).expect_err("the save point is refused");
        assert_eq!(e.record.head(), head, "a refused rollback does not rewind the record");
        assert_eq!(e.record.pending(), pending, "a refused rollback commits no pending row");
        assert_eq!(e.fingerprint().expect("fingerprint"), fp, "a refused rollback keeps the world");
        err
    }

    /// A store that fails one append, after `fail_after` more successful ones.
    struct FailsLater {
        inner: MemStore,
        fail_after: Option<u32>,
    }

    impl EventStore for FailsLater {
        fn head(&self) -> Head {
            self.inner.head()
        }
        fn append(&mut self, rows: &[Row], snapshot: Option<&SnapshotWrite>) -> Result<Head, StoreError> {
            let left = self.fail_after;
            self.fail_after = left.and_then(|n| n.checked_sub(1));
            if left == Some(0) {
                return Err(StoreError::Io("injected append failure".into()));
            }
            self.inner.append(rows, snapshot)
        }
        fn rows(&self, from: EventSeq, to: EventSeq) -> Result<Vec<Row>, StoreError> {
            self.inner.rows(from, to)
        }
        fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError> {
            self.inner.current_snapshot()
        }
        fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
            self.inner.kept_snapshot(seq)
        }
        fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError> {
            self.inner.kept_seqs()
        }
        fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError> {
            self.inner.put_checkpoint(seq, bytes)
        }
        fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
            self.inner.checkpoint(seq)
        }
        fn anchor(&self) -> Result<Option<Head>, StoreError> {
            self.inner.anchor()
        }
        fn manifest(&self) -> Result<Option<Versions>, StoreError> {
            self.inner.manifest()
        }
    }

    /// An engine with `cfg` after a rollback to a save point of the bare configuration: the rewind is
    /// appended, the `RolledBack` row with the snapshot of the engine's configuration is not.
    fn failed_rollback_commit(cfg: &EngineConfig) -> Engine<FailsLater> {
        let mut e = bare(15);
        let sp = e.save_point().expect("save point");
        e.close().expect("close");
        let store = FailsLater { inner: e.into_store(), fail_after: None };
        let mut e = Engine::open(store, Some(cfg.clone())).expect("open with another configuration");

        e.record.store_mut().fail_after = Some(1);
        match e.rollback(sp) {
            Err(RollbackError::Commit(m)) => assert!(m.contains("injected"), "{m}"),
            other => panic!("expected a failed commit after the rewind, got {other:?}"),
        }
        assert!(e.degraded().is_some());
        assert!(e.record.pending() > 0, "the RolledBack row waits for the retry");
        e
    }

    /// The retry before the next input must write the snapshot of the engine's configuration too:
    /// without it the rows that follow are replayed under the configuration of the save point.
    #[test]
    fn the_retry_of_a_failed_rollback_commit_stores_the_config_of_the_engine() {
        let mut cfg = EngineConfig::bare();
        cfg.sim.offscreen_fed = !cfg.sim.offscreen_fed;
        let mut e = failed_rollback_commit(&cfg);

        // The store works again: the next input commits the kept row first, then runs.
        e.advance(Span::hours(72)).expect("advance");
        assert!(e.degraded().is_none());
        // Left without `close`: the save holds only what the retry and the run committed.
        let (fp, now) = (e.fingerprint().expect("fingerprint"), e.now());
        let again = Engine::open(e.into_store(), None).expect("reopen");
        assert_eq!(again.config(), &cfg);
        assert_eq!((again.fingerprint().expect("fingerprint"), again.now()), (fp, now));
    }

    /// The largest row limit (`--save-every` takes any u64) leaves no room above the count of a due
    /// snapshot: the rows logged while it waits must not overflow it.
    #[test]
    fn a_due_snapshot_with_the_largest_row_limit_does_not_overflow_the_row_count() {
        let mut cfg = EngineConfig::bare();
        cfg.snapshot_every_rows = u64::MAX;
        let mut e = failed_rollback_commit(&cfg);
        // `save_point` logs its row before the commit that retries the failed one.
        let sp = e.save_point().expect("save point");
        assert!(e.degraded().is_none());
        assert!(e.save_points().expect("save points").contains(&sp));
        let again = Engine::open(e.into_store(), None).expect("reopen");
        assert_eq!(again.config(), &cfg);
    }

    /// The names generator is compared before the world is derived (seconds for a planet). The
    /// stored configuration here cannot be derived from, so an open that derives first reports
    /// that instead, as it does for a save of this build's generator.
    #[test]
    fn another_names_generator_is_refused_before_the_world_is_derived() {
        let open_edited = |names: Option<Hash128>| {
            let mut e = bare(13);
            let mut v: serde_json::Value =
                canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
            v["cfg"]["cosmos_subdiv"] = 0.into();
            if let Some(h) = names {
                v["names_generator"] = serde_json::to_value(h).expect("hash");
            }
            let bytes = serde_json::to_vec(&v).expect("bytes");
            e.record
                .commit(Some(SnapshotWrite { bytes, keep: false }))
                .expect("the record takes any snapshot bytes");
            Engine::open(e.into_store(), None).map(|_| ()).expect_err("refused")
        };
        match open_edited(None) {
            LoadError::Genesis(GenesisError::Config(m)) => assert!(m.contains("cosmos_subdiv"), "{m}"),
            other => panic!("expected a refused configuration, got {other:?}"),
        }
        let engine = genesis::world_names().generator_hash().expect("names generator hash");
        match open_edited(Some(Hash128::ZERO)) {
            LoadError::NamesGenerator { save, engine: g } => assert_eq!((save, g), (Hash128::ZERO, engine)),
            other => panic!("expected a names generator mismatch, got {other:?}"),
        }
    }

    /// The home and the genesis year of the save must be the derived ones, or the roster and the
    /// clock would belong to another world than the state. A changed `sim` (it decides which homes
    /// are livable) is named as the reason; under the saved one the build has drifted.
    #[test]
    fn a_save_whose_home_or_year_is_derived_differently_is_refused() {
        let open_moved = |moves: fn(&mut genesis::GenesisInfo), over: Option<EngineConfig>| {
            let mut e = bare(16);
            moves(&mut e.info);
            let bytes = e.snapshot_bytes().expect("snapshot");
            e.record
                .commit(Some(SnapshotWrite { bytes, keep: false }))
                .expect("the record takes any snapshot bytes");
            Engine::open(e.into_store(), over).map(|_| ())
        };
        let mut sim = EngineConfig::bare();
        sim.sim.max_catchup_days = 10;
        let mut other = EngineConfig::bare();
        other.snapshot_every_rows += 1;

        open_moved(|_| {}, Some(sim.clone())).expect("a sim override that moves nothing is taken");
        let moves: [fn(&mut genesis::GenesisInfo); 2] = [|i| i.home_site.nth += 1, |i| i.year += 2000.0];
        for m in moves {
            match open_moved(m, Some(sim.clone())) {
                Err(LoadError::WorldKeys(m)) => assert!(m.starts_with("sim (home "), "{m}"),
                r => panic!("expected a refused override, got {r:?}"),
            }
            for over in [None, Some(other.clone())] {
                match open_moved(m, over) {
                    Err(LoadError::Drift(m)) => assert!(m.starts_with("home "), "{m}"),
                    r => panic!("expected drift, got {r:?}"),
                }
            }
        }
    }

    /// A healthy store whose save point is of an older snapshot format (its scene lacks fields this
    /// format requires): the rollback names the format and changes nothing, the open is a version
    /// mismatch. Neither reports the first missing field.
    #[test]
    fn an_older_save_point_is_refused_by_its_format_on_rollback_and_open() {
        let mut e = bare(7);
        let mut old: serde_json::Value =
            canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
        old["format"] = serde_json::json!(3);
        old["scenes"] = serde_json::json!([{ "id": 1 }]);
        let bytes = serde_json::to_vec(&old).expect("bytes");
        let seq = e
            .record
            .commit(Some(SnapshotWrite { bytes, keep: true }))
            .expect("the record takes any snapshot bytes")
            .seq;
        match refused_rollback(&mut e, seq) {
            RollbackError::VersionMismatch { save, .. } => assert_eq!(save, "snapshot format 3"),
            other => panic!("expected a version mismatch, got {other:?}"),
        }
        match Engine::open(e.into_store(), None).map(|_| ()) {
            Err(LoadError::VersionMismatch { save, .. }) => assert_eq!(save, "snapshot format 3"),
            other => panic!("expected a version mismatch, got {other:?}"),
        }
    }

    /// A rollback keeps a healthy save point of another format apart from a damaged one, as a load
    /// does (ARCHITECTURE.md 10.3: exit 3, not 2).
    #[test]
    fn a_rollback_refusal_keeps_the_format_mismatch_apart() {
        let other = SnapshotRefusal::Version {
            save: "snapshot format 3".into(),
            engine: format!("snapshot format {SNAPSHOT_FORMAT}"),
        };
        match RollbackError::from(other) {
            RollbackError::VersionMismatch { save, engine } => {
                assert_eq!(save, "snapshot format 3");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            e => panic!("expected a version mismatch, got {e:?}"),
        }
        match RollbackError::from(SnapshotRefusal::Unreadable("missing field".into())) {
            RollbackError::Snapshot(d) => assert_eq!(d, "missing field"),
            e => panic!("expected a snapshot error, got {e:?}"),
        }
    }

    /// A save point of another snapshot format is a version mismatch, as on open, and it is
    /// refused before the record is rewound (ARCHITECTURE.md 10.2).
    #[test]
    fn a_save_point_of_another_snapshot_format_is_not_restored() {
        let mut e = bare(11);
        let sp = e.save_point().expect("save point");
        let mut v: serde_json::Value =
            canon::from_json_bytes(&e.record.kept_snapshot(sp).expect("kept bytes")).expect("json");
        v.as_object_mut()
            .expect("object")
            .insert("format".into(), (SNAPSHOT_FORMAT - 1).into());
        let bytes = serde_json::to_vec(&v).expect("bytes");
        let old = e
            .record
            .commit(Some(SnapshotWrite { bytes, keep: true }))
            .expect("the record takes any snapshot bytes")
            .seq;
        match refused_rollback(&mut e, old) {
            RollbackError::VersionMismatch { save, engine } => {
                assert_eq!(save, format!("snapshot format {}", SNAPSHOT_FORMAT - 1));
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {other:?}"),
        }
        e.rollback(sp).expect("the save point of this format still restores");
    }

    /// A read-only engine writes nothing, whatever its store allows: `MemStore` takes every append,
    /// so the engine itself has to refuse before the rewind.
    #[test]
    fn a_read_only_engine_refuses_a_rollback_before_the_rewind() {
        let mut e = bare(14);
        let sp = e.save_point().expect("save point");
        e.advance(Span::hours(1)).expect("advance");
        e.close().expect("close");
        let mut ro = Engine::open_read_only(e.into_store(), None).expect("read-only open");
        ro.advance(Span::hours(1)).expect("a read-only engine advances in memory");
        assert!(ro.record.pending() > 0, "the in-memory run left rows a rewind would commit");
        match refused_rollback(&mut ro, sp) {
            RollbackError::Store(StoreError::ReadOnly(m)) => assert!(m.contains("read-only"), "{m}"),
            other => panic!("expected a read-only refusal, got {other:?}"),
        }
    }

    /// A save point of the same seed but another genesis spec is another world: it is refused
    /// before the record is rewound, not by the load that follows the rewind.
    #[test]
    fn a_save_point_of_another_genesis_spec_is_not_restored() {
        let mut e = bare(12);
        let sp = e.save_point().expect("save point");
        e.spec.persons += 1;
        match refused_rollback(&mut e, sp) {
            RollbackError::Snapshot(m) => assert!(m.contains("another world"), "{m}"),
            other => panic!("expected a refused snapshot, got {other:?}"),
        }
    }
}
