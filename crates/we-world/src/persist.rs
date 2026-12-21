//! Loading, replay and rollback (ARCHITECTURE.md 10.2; w1 3.3, 3.32, 4.1).
//!
//! A save is the record: the manifest, the event rows and snapshots. Opening restores the latest
//! snapshot, re-derives the oracles from `(seed, GenesisSpec, config)`, checks them against the
//! planet record of the log and replays the logged inputs after the snapshot (controller
//! decisions, watch points, scene requests, long skips) up to the last committed instant. The
//! engine regenerates every other row itself; during replay nothing is appended.
use crate::config::EngineConfig;
use crate::engine::{versions, Engine, Snapshot, SNAPSHOT_FORMAT};
use crate::error::{LoadError, RollbackError};
use crate::events::WorldEvent;
use crate::genesis;
use std::collections::{BTreeMap, BTreeSet};
use we_core::canon;
use we_core::id::EventSeq;
use we_core::record::{EventStore, Record, Row, RowBody, SEGMENT_ROWS};
use we_core::time::Epoch;
use we_cosmos::assembly::PlanetMaterialized;

impl<S: EventStore> Engine<S> {
    /// Opens a save. `cfg_override` replaces the stored configuration (a different configuration
    /// may make the replayed tail diverge from the original run; the planet check still applies),
    /// but it may not change a genesis-defining key (`EngineConfig::WORLD_KEYS`). The save's
    /// format, engine, RNG and embedded-data versions must be this build's. Appends a `Resumed` row.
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
        let snap: Snapshot =
            canon::from_json_bytes(&bytes).map_err(|e| LoadError::Snapshot(e.to_string()))?;
        if snap.format != SNAPSHOT_FORMAT {
            return Err(LoadError::Snapshot(format!("format {}", snap.format)));
        }
        if let Some(over) = &cfg_override {
            let bad = snap.cfg.world_key_changes(over);
            if !bad.is_empty() {
                return Err(LoadError::WorldKeys(bad.join(", ")));
            }
        }
        let cfg = cfg_override.unwrap_or_else(|| snap.cfg.clone());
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
            record,
            replaying: false,
            events: 0,
            rows_since_snapshot: 0,
            free_classes: crate::dispatch::free_classes(),
            read_only: false,
            links: we_links::registry::standard(),
            failures: Vec::new(),
        };
        e.or.cfg = e.cfg.sim.clone();
        e.load_snapshot(&bytes).map_err(LoadError::Snapshot)?;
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
        let fingerprint = e.fingerprint();
        e.emit(WorldEvent::Resumed { fingerprint });
        e.commit(false, false)
            .map_err(|x| LoadError::Replay(x.to_string()))?;
        Ok(e)
    }

    /// Re-applies logged inputs in order and runs the clock up to each of them.
    fn replay(&mut self, rows: &[Row]) -> Result<(), LoadError> {
        self.replaying = true;
        let mut result = Ok(());
        for row in rows {
            let RowBody::Event(ev) = &row.body else {
                continue;
            };
            let Ok(Some(w)) = ev.decode::<WorldEvent>() else {
                continue;
            };
            if !w.is_input() {
                continue;
            }
            if row.at > self.st.now {
                self.run(row.at, true);
            }
            if self.st.now != row.at && !matches!(w, WorldEvent::Advanced { .. }) {
                result = Err(LoadError::Replay(format!(
                    "row {} at {:?}, world at {:?}",
                    row.seq.0, row.at, self.st.now
                )));
                break;
            }
            self.apply_input(&w);
        }
        self.replaying = false;
        result
    }

    /// Applies one logged input.
    fn apply_input(&mut self, w: &WorldEvent) {
        match w {
            WorldEvent::Attached { controller, person } => {
                self.next_controller = controller.0.saturating_sub(1);
                let _ = self.attach(*person, crate::control::ControlMode::External);
            }
            WorldEvent::Detached {
                controller,
                died: false,
                ..
            } => {
                let _ = self.detach(*controller);
            }
            WorldEvent::IntentSubmitted {
                controller,
                normalized,
                issues,
                ..
            } => {
                let _ = self.observe(*controller);
                self.apply_intent(*controller, normalized, issues);
                self.settle();
            }
            WorldEvent::Deferred { controller, .. } => {
                self.defer_inner(*controller);
                self.settle();
            }
            WorldEvent::Waited {
                controller,
                minutes,
                ..
            } => {
                self.wait_inner(*controller, we_core::time::Span::minutes(*minutes));
                self.settle();
            }
            WorldEvent::Autopilot { controller, on } => {
                let _ = self.set_autopilot(*controller, *on);
            }
            WorldEvent::Watch { site, on } => self.watch(*site, *on),
            WorldEvent::SceneRequested { spec } => {
                let _ = self.open_scene_inner((**spec).clone(), None);
            }
            WorldEvent::PlannedRequested { person } => {
                let _ = self.open_planned_inner(*person);
            }
            WorldEvent::ActorAdmitted { scene, actor, .. } => {
                if let Some(p) = actor.person() {
                    let _ = self.admit(*scene, p);
                }
            }
            WorldEvent::LongSkip { to, .. } => self.long_skip(*to),
            WorldEvent::Advanced { to } if *to > self.st.now => {
                self.run(*to, true);
            }
            _ => {}
        }
    }

    /// Returns the world to a save point (w1 3.32). The record keeps the abandoned line; the
    /// in-memory world is untouched when the save point cannot be read.
    pub fn rollback(&mut self, to: EventSeq) -> Result<(), RollbackError> {
        if !self.record.save_points()?.contains(&to) {
            return Err(RollbackError::NotKept(to));
        }
        let kept = self.record.kept_snapshot(to)?;
        let probe: Snapshot =
            canon::from_json_bytes(&kept).map_err(|e| RollbackError::Snapshot(e.to_string()))?;
        if probe.format != SNAPSHOT_FORMAT || probe.seed != self.seed {
            return Err(RollbackError::Snapshot(
                "save point of another world or format".into(),
            ));
        }
        let at = self.st.now;
        let bytes = self.record.rewind(to, at)?;
        self.load_snapshot(&bytes)
            .map_err(RollbackError::Snapshot)?;
        self.rows_since_snapshot = 0;
        let fingerprint = self.fingerprint();
        self.emit(WorldEvent::RolledBack { to, fingerprint });
        self.commit(false, false)
            .map_err(|e| RollbackError::Snapshot(e.to_string()))?;
        Ok(())
    }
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
