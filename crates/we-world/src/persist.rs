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
        let roster = genesis::roster(snap.seed, &snap.spec, &cfg, &derived, snap.roster)?;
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
            self.apply_input(w, row.at, &log[i + 1..])
                .map_err(|e| replay_error(row, e))?;
            // The run that skipped settles right after the skip.
            settled = matches!(w, WorldEvent::LongSkip { .. });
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
            WorldEvent::Detached { controller, .. } => {
                self.detach(*controller).map_err(|e| format!("detach: {e}"))?;
            }
            WorldEvent::Observed { controller } => {
                self.attached(*controller, "observe")?;
                // Logged only at a decision point; elsewhere looking changes nothing.
                if !self.sessions.get(controller).is_some_and(|s| self.needs_decision(s)) {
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
                | WorldEvent::Detached { .. }
                | WorldEvent::IntentSubmitted { .. }
                | WorldEvent::Observed { .. }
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
mod decision_replay_tests {
    use super::*;
    use crate::control::{BodyFilter, ControlMode, MenuKind};
    use we_contracts::control::{Controller, Decision, Intent, MoveId, Observation};
    use we_contracts::keys::{ControllerId, SceneKey};
    use we_contracts::scales::{CastTier, SceneKind};
    use we_contracts::scene::{CastRole, SceneSpec};
    use we_core::event::{Event, Scope};
    use we_core::id::{ActorId, PersonId, PlaceId, SceneId, WorldSeed};
    use we_core::record::MemStore;
    use we_core::time::Span;

    fn world(seed: u64, persons: u32, hours: i64) -> Engine<MemStore> {
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = persons;
        let mut e =
            Engine::genesis(WorldSeed(seed), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
        e.run_until_decision(Span::hours(hours)).unwrap();
        e
    }

    /// Opens a scene of `cast` at the clock, at the place of its first member.
    fn open_now(e: &mut Engine<MemStore>, cast: &[PersonId]) {
        let place = e.st.whereabouts.place_of(ActorId::Person(cast[0])).unwrap();
        open_at(e, place, cast);
    }

    /// Opens a scene of `cast` at `place`, whose first moment is due now.
    fn open_at(e: &mut Engine<MemStore>, place: PlaceId, cast: &[PersonId]) -> SceneId {
        e.open_scene(SceneSpec {
            key: SceneKey::new("t.now").unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.now(),
            step: Span::seconds(30),
            cast: cast
                .iter()
                .map(|p| CastRole {
                    actor: ActorId::Person(*p),
                    tier: CastTier::Lead,
                    side: None,
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect(),
            ends: vec![],
            max_moments: 20,
            beats: vec![],
        })
        .unwrap()
    }

    /// Uncontrolled persons who are awake at the clock: in a scene a controller of theirs owes a
    /// decision. Outside scenes a body stands at its last daily step, inside the night, so it is
    /// read from a copy of the world brought to the clock, as a scene that opens brings its cast.
    fn awake(e: &Engine<MemStore>) -> Vec<PersonId> {
        let mut st = e.st.clone();
        e.candidates(&BodyFilter::default())
            .into_iter()
            .map(|c| c.person)
            .filter(|p| {
                we_sim::daily::catch_up_person(&mut st, &e.or, *p, e.now());
                let p = st.people.get(*p).unwrap();
                p.core.alive && p.body.as_ref().is_some_and(|b| !b.asleep())
            })
            .collect()
    }

    /// The first exit on the menu of `c`, at his decision point, and where it leads.
    fn first_exit(e: &mut Engine<MemStore>, c: ControllerId) -> (MoveId, PlaceId) {
        e.observe(c).unwrap();
        e.sessions[&c]
            .menu
            .iter()
            .find_map(|m| match &m.kind {
                MenuKind::Go { to } | MenuKind::Leave { to } => Some((m.id, *to)),
                _ => None,
            })
            .expect("an exit")
    }

    /// Who came to the scene after its open: at its door, and let in.
    fn arrived(e: &Engine<MemStore>, id: SceneId) -> (Vec<ActorId>, Vec<ActorId>) {
        let run = &e.scenes[&id];
        (run.at_door.keys().copied().collect(), run.visitors.iter().copied().collect())
    }

    /// Where the first row that `want` accepts stands in the log.
    fn row_of(e: &Engine<MemStore>, want: impl Fn(&WorldEvent) -> bool) -> usize {
        e.god().events_of::<WorldEvent>().unwrap().iter().position(want).expect("the row")
    }

    /// The head of a world in the daily mode, attached and at a decision point.
    fn head_to_decide(seed: u64) -> (Engine<MemStore>, PersonId, ControllerId) {
        let mut e = world(seed, 6, 8);
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        e.run_until_decision(Span::hours(1)).unwrap();
        assert_eq!(e.waiting(), vec![c]);
        (e, who, c)
    }

    /// Answers `then`, after a first menu pick when `pick` is set.
    struct Script {
        pick: bool,
        then: Decision,
    }

    impl Controller for Script {
        fn decide(&mut self, obs: &Observation) -> Decision {
            if std::mem::take(&mut self.pick) {
                let safe = |v: &str| crate::observe::SAFE_VERBS.contains(&v);
                let row = obs.menu.iter().find(|m| safe(m.verb.as_str())).expect("a safe verb");
                return Decision::Act(Intent::pick(row.id));
            }
            self.then.clone()
        }
    }

    /// The first moment of a scene opened at the clock is made ready by the run that asks the
    /// controller; its `Advanced` row follows the decision in the log.
    #[test]
    fn a_scripted_decision_in_a_scene_opened_at_the_clock_is_replayed() {
        let wait = Decision::Wait(Span::minutes(1));
        for (pick, then) in [(false, wait.clone()), (false, Decision::Defer), (true, wait)] {
            // The first moment alone, then several.
            for span in [Span::ZERO, Span::minutes(5)] {
                let case = format!("pick {pick}, {then:?}, {span:?}");
                let script = |pick| Box::new(Script { pick, then: then.clone() });
                let mut e = world(71, 4, 11);
                let p: Vec<PersonId> =
                    e.candidates(&BodyFilter::default()).into_iter().map(|c| c.person).collect();
                let c = e.attach(p[0], ControlMode::Scripted(script(pick))).unwrap();
                open_now(&mut e, &p[..2]);
                e.run_until_decision(span).unwrap();
                // The decision is the next input after the scene request.
                let log = e.god().events_of::<WorldEvent>().unwrap();
                let next = log
                    .iter()
                    .filter(|w| w.is_input())
                    .skip_while(|w| !matches!(w, WorldEvent::SceneRequested { .. }))
                    .nth(1);
                assert!(
                    match next {
                        Some(WorldEvent::Observed { controller }) => !pick && *controller == c,
                        Some(WorldEvent::IntentSubmitted { controller, .. }) => pick && *controller == c,
                        _ => false,
                    },
                    "{case}: {next:?}"
                );
                let (fp, now) = (e.fingerprint().unwrap(), e.now());
                let mut again = Engine::open(e.into_store(), None)
                    .unwrap_or_else(|x| panic!("{case}: {x}"));
                // A reopened session has lost its in-process controller; that mark is state.
                again.reattach(c, script(false)).unwrap();
                assert_eq!((again.fingerprint().unwrap(), again.now()), (fp, now), "{case}");
            }
        }
    }

    /// Two outside controllers owe a decision at one instant, the first in the later scene:
    /// `advance` defers them one by one and settles after each, as the replay does.
    #[test]
    fn deferrals_in_two_scenes_due_at_one_instant_are_replayed() {
        let mut e = world(71, 6, 11);
        let p: Vec<PersonId> =
            e.candidates(&BodyFilter::default()).into_iter().map(|c| c.person).collect();
        let c0 = e.attach(p[0], ControlMode::External).unwrap();
        let c1 = e.attach(p[1], ControlMode::External).unwrap();
        assert!(c0 < c1);
        open_now(&mut e, &[p[1]]);
        open_now(&mut e, &[p[0]]);
        let r = e.advance(Span::minutes(2)).unwrap();
        assert!(r.deferred >= 2, "{}", r.deferred);
        let log = e.god().events_of::<WorldEvent>().unwrap();
        let deferred = |c: ControllerId| {
            log.iter()
                .position(|w| matches!(w, WorldEvent::Deferred { controller, .. } if *controller == c))
                .unwrap()
        };
        let between = &log[deferred(c0)..deferred(c1)];
        assert!(between.iter().any(|w| matches!(w, WorldEvent::MomentResolved { .. })), "{between:?}");
        let (fp, now) = (e.fingerprint().unwrap(), e.now());
        let again = Engine::open(e.into_store(), None).unwrap();
        assert_eq!((again.fingerprint().unwrap(), again.now()), (fp, now));
    }

    /// An outside controller who looks at his decision point does not run the due moment of a
    /// scene that others have just opened; neither does the replay of that look.
    #[test]
    fn replaying_a_look_runs_no_due_moment_of_another_scene() {
        let (mut e, who, c) = head_to_decide(85);
        let other = e
            .candidates(&BodyFilter::default())
            .into_iter()
            .map(|x| x.person)
            .find(|p| *p != who)
            .unwrap();
        open_now(&mut e, &[other]);
        e.observe(c).unwrap();
        e.commit_input().unwrap();
        let log = e.god().events_of::<WorldEvent>().unwrap();
        assert!(matches!(log.last(), Some(WorldEvent::Observed { controller }) if *controller == c));
        let moments = |e: &Engine<MemStore>| -> Vec<(bool, u32)> {
            e.scenes.values().map(|r| (r.ready, r.scene.moment)).collect()
        };
        assert_eq!(moments(&e), [(false, 0)]);
        let fp = e.fingerprint().unwrap();
        let again = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(moments(&again), [(false, 0)]);
        assert_eq!(again.fingerprint().unwrap(), fp);
    }

    /// An in-process controller in the daily mode is asked after the due moment of a scene that
    /// others have just opened; the replay of his look finds that moment resolved too.
    #[test]
    fn replaying_a_scripted_look_runs_the_moments_resolved_before_it() {
        let (mut e, who, c) = head_to_decide(85);
        let then = Decision::Wait(Span::minutes(1));
        e.reattach(c, Box::new(Script { pick: false, then })).unwrap();
        let other = e
            .candidates(&BodyFilter::default())
            .into_iter()
            .map(|x| x.person)
            .find(|p| *p != who)
            .unwrap();
        open_now(&mut e, &[other]);
        e.run_until_decision(Span::ZERO).unwrap();
        let moments = |e: &Engine<MemStore>| -> Vec<(bool, u32)> {
            e.scenes.values().map(|r| (r.ready, r.scene.moment)).collect()
        };
        let live = moments(&e);
        assert_ne!(live, [(false, 0)], "the first moment is resolved");
        let rows = e.god().events(EventSeq(1), EventSeq(u64::MAX)).unwrap();
        let find = |want: &dyn Fn(&WorldEvent) -> bool| -> EventSeq {
            rows.iter()
                .rev()
                .find(|(_, ev)| ev.decode::<WorldEvent>().unwrap().is_some_and(|w| want(&w)))
                .map(|(seq, _)| *seq)
                .unwrap()
        };
        let look = find(&|w| matches!(w, WorldEvent::Observed { controller } if *controller == c));
        assert!(find(&|w| matches!(w, WorldEvent::MomentResolved { .. })) < look);
        // The log up to the look alone: nothing after it can run the moment.
        let mut store = e.into_store();
        store.truncate(look);
        let head = store.head();
        store.set_anchor(Some(head));
        let again = Engine::open(store, None).unwrap();
        assert_eq!(moments(&again), live);
    }

    /// Takes the first exit when `go` is set, then waits.
    struct Walk {
        go: bool,
    }

    impl Controller for Walk {
        fn decide(&mut self, obs: &Observation) -> Decision {
            if std::mem::take(&mut self.go) {
                let exit = obs.menu.iter().find(|m| m.verb.as_str() == "go" && m.target.is_some());
                return Decision::Act(Intent::pick(exit.expect("an exit").id));
            }
            Decision::Wait(Span::minutes(1))
        }
    }

    /// The due moment of a scene that waits for its outside controller is made ready before an
    /// in-process controller is asked: who walks to its place then is not there in that moment,
    /// live and on replay.
    #[test]
    fn a_moment_made_ready_before_a_scripted_walk_is_replayed_before_it() {
        let (mut e, who, c) = head_to_decide(85);
        let (_, to) = first_exit(&mut e, c);
        let host = awake(&e)[0];
        let c2 = e.attach(host, ControlMode::External).unwrap();
        let id = open_at(&mut e, to, &[host]);
        e.reattach(c, Box::new(Walk { go: true })).unwrap();
        e.run_until_decision(Span::ZERO).unwrap();

        assert_eq!(e.waiting(), vec![c2]);
        assert_eq!(e.st.whereabouts.place_of(ActorId::Person(who)), Some(to));
        let ready = row_of(&e, |w| matches!(w, WorldEvent::MomentReady { scene, i: 0 } if *scene == id));
        let walk = row_of(
            &e,
            |w| matches!(w, WorldEvent::IntentSubmitted { controller, .. } if *controller == c),
        );
        assert!(ready < walk, "ready {ready}, walk {walk}");
        assert_eq!(arrived(&e, id), (vec![], vec![]));

        let fp = e.fingerprint().unwrap();
        let mut again = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(arrived(&again, id), (vec![], vec![]));
        // A reopened session has lost its in-process controller; that mark is state.
        again.reattach(c, Box::new(Walk { go: false })).unwrap();
        assert_eq!(again.fingerprint().unwrap(), fp);
    }

    /// `advance` makes the due moments of two scenes ready before it defers the first of their
    /// controllers: who leaves the one scene for the place of the other is not there in its first
    /// moment, live and on replay.
    #[test]
    fn moments_made_ready_before_a_deferral_are_replayed_before_it() {
        let (mut e, who, c) = head_to_decide(85);
        let others = awake(&e);
        let (keeper, host) = (others[0], others[1]);
        let c1 = e.attach(keeper, ControlMode::External).unwrap();
        let c2 = e.attach(host, ControlMode::External).unwrap();
        // The first scene waits for the keeper alone: the head has chosen to leave it.
        open_now(&mut e, &[who, keeper]);
        e.run_until_decision(Span::ZERO).unwrap();
        let (go, to) = first_exit(&mut e, c);
        e.submit(c, Intent::pick(go)).unwrap();
        assert!(e.sessions[&c].pending.is_some(), "the moment waits for the keeper");
        let id = open_at(&mut e, to, &[host]);
        e.advance(Span::ZERO).unwrap();

        assert_eq!(e.st.whereabouts.place_of(ActorId::Person(who)), Some(to));
        let deferred = |c: ControllerId| {
            row_of(&e, |w| matches!(w, WorldEvent::Deferred { controller, .. } if *controller == c))
        };
        let ready = row_of(&e, |w| matches!(w, WorldEvent::MomentReady { scene, i: 0 } if *scene == id));
        let (first, second) = (deferred(c1), deferred(c2));
        assert!(ready < first && first < second, "{ready} {first} {second}");
        assert_eq!(e.scenes[&id].scene.moment, 1);
        assert_eq!(arrived(&e, id), (vec![], vec![]));

        let fp = e.fingerprint().unwrap();
        let again = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(arrived(&again, id), (vec![], vec![]));
        assert_eq!(again.fingerprint().unwrap(), fp);
    }

    /// Opens the save of `e` with a forged `Observed` row of `c` at its end; the replay error
    /// without its row prefix.
    fn refused_look(mut e: Engine<MemStore>, c: ControllerId) -> String {
        e.commit_input().unwrap();
        let at = e.now();
        let seq = e.record.head().seq.0 + 1;
        let mut r = Record::open(e.into_store()).unwrap();
        r.add_events([Event::new(at, Scope::World, &WorldEvent::Observed { controller: c }).unwrap()]);
        r.commit(None).unwrap();
        match Engine::open(r.into_store(), None) {
            Err(LoadError::Replay(m)) => m
                .strip_prefix(&format!("row {seq}: "))
                .unwrap_or_else(|| panic!("not row {seq}: {m}"))
                .to_string(),
            Err(x) => panic!("expected a replay error, got {x}"),
            Ok(_) => panic!("expected a replay error, the save opened"),
        }
    }

    #[test]
    fn a_logged_look_away_from_a_decision_point_fails_the_open() {
        let (mut e, _, c) = head_to_decide(85);
        e.set_autopilot(c, true).unwrap();
        let none = format!("observe: controller {c:?} has no decision to make");
        assert_eq!(refused_look(e, c), none, "on autopilot");
        let (mut e, _, c) = head_to_decide(85);
        e.wait(c, Span::minutes(90)).unwrap();
        assert_eq!(refused_look(e, c), none, "busy");
        let ghost = ControllerId(99);
        let (e, _, _) = head_to_decide(85);
        assert_eq!(
            refused_look(e, ghost),
            format!("observe: controller {ghost:?} is not attached")
        );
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

    /// A store that cannot take the `Resumed` row is a failure of the store, not a damaged save.
    #[test]
    fn a_store_failure_while_opening_is_not_a_failed_replay() {
        let mut e = bare(16);
        e.close().expect("close");
        let store = FailsLater { inner: e.into_store(), fail_after: Some(0) };
        match Engine::open(store, None) {
            Err(LoadError::Store(StoreError::Io(m))) => assert!(m.contains("injected"), "{m}"),
            Err(other) => panic!("expected the error of the store, got {other:?}"),
            Ok(_) => panic!("the Resumed row was not committed"),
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
