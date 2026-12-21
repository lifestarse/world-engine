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
use we_core::record::{EventStore, Record, Row, RowBody};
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
        let rows = record.live_rows(EventSeq(1))?;
        // The planet of the log must be the planet this build derives (ARCHITECTURE.md 8.1).
        if let Some(model) = derived.model.as_ref() {
            let rec = rows.iter().find_map(|r| match &r.body {
                RowBody::Event(e) => e.decode::<PlanetMaterialized>().ok().flatten(),
                _ => None,
            });
            match rec {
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
        };
        e.or.cfg = e.cfg.sim.clone();
        e.load_snapshot(&bytes).map_err(LoadError::Snapshot)?;
        // Rows after the last snapshot mark of the live line are replayed.
        let cut = rows
            .iter()
            .rposition(|r| matches!(r.body, RowBody::Snapshot { .. }))
            .map_or(0, |i| i + 1);
        e.replay(&rows[cut..])?;
        if read_only {
            e.read_only = true;
            return Ok(e);
        }
        let fingerprint = e
            .fingerprint()
            .map_err(|x| LoadError::Snapshot(x.to_string()))?;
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
                if let Some(fault) = self.run(row.at, true).fault {
                    result = Err(LoadError::Replay(format!("row {}: {fault}", row.seq.0)));
                    break;
                }
            }
            if self.st.now != row.at && !matches!(w, WorldEvent::Advanced { .. }) {
                result = Err(LoadError::Replay(format!(
                    "row {} at {:?}, world at {:?}",
                    row.seq.0, row.at, self.st.now
                )));
                break;
            }
            if let Err(e) = self.apply_input(row.seq, &w) {
                result = Err(e);
                break;
            }
        }
        self.replaying = false;
        result
    }

    /// Applies one logged input (row `seq`); an engine error of the world loop that runs after
    /// it is returned as a replay error of that row.
    fn apply_input(&mut self, seq: EventSeq, w: &WorldEvent) -> Result<(), LoadError> {
        let at_row = |e: String| LoadError::Replay(format!("row {}: {e}", seq.0));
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
                self.settle().map_err(|e| at_row(e.to_string()))?;
            }
            WorldEvent::Deferred { controller, .. } => {
                self.defer_inner(*controller);
                self.settle().map_err(|e| at_row(e.to_string()))?;
            }
            WorldEvent::Waited {
                controller,
                minutes,
                ..
            } => {
                self.wait_inner(*controller, we_core::time::Span::minutes(*minutes));
                self.settle().map_err(|e| at_row(e.to_string()))?;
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
            WorldEvent::LongSkip { to, .. } => {
                self.long_skip(*to).map_err(|e| at_row(e.to_string()))?;
            }
            WorldEvent::Advanced { to } if *to > self.st.now => {
                if let Some(fault) = self.run(*to, true).fault {
                    return Err(at_row(fault));
                }
            }
            _ => {}
        }
        Ok(())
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
        let fingerprint = self
            .fingerprint()
            .map_err(|e| RollbackError::Snapshot(e.to_string()))?;
        self.emit(WorldEvent::RolledBack { to, fingerprint });
        self.commit(false, false)
            .map_err(|e| RollbackError::Snapshot(e.to_string()))?;
        Ok(())
    }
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
