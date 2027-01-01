//! Writes events and gaps to the record, commits it, takes and loads snapshots, and gives the versions a save is stamped with.

use super::*;

impl<S: EventStore> Engine<S> {
    pub(crate) fn snapshot_bytes(&self) -> Result<Vec<u8>, EngineError> {
        let names_generator = self
            .or
            .names
            .generator_hash()
            .map_err(|e| EngineError::Snapshot(e.to_string()))?;
        let described = self.described.as_ref().map(Described::key).transpose();
        let snap = SnapshotRef {
            format: SNAPSHOT_FORMAT,
            seed: self.seed,
            names_generator,
            spec: &self.spec,
            cfg: &self.cfg,
            info: &self.info,
            rosters: self.epochs(),
            state: &self.st,
            link: &self.link,
            scenes: self.scenes.values().collect(),
            sessions: self.sessions.values().collect(),
            watch: self.watch.iter().copied().collect(),
            next_controller: self.next_controller,
            reported_dead: self.reported_dead.iter().copied().collect(),
            ended: self.ended,
            acts_ext: &self.acts_ext,
            places: (self.graphs != self.graphs_of_state()).then_some(&self.graphs),
            described: described.map_err(|e| EngineError::Snapshot(e.to_string()))?,
        };
        canon::to_canon_bytes(&snap).map_err(|e| EngineError::Snapshot(e.to_string()))
    }

    /// BLAKE2b-128 of the canonical snapshot (ARCHITECTURE.md 11 determinism tests). A world
    /// whose snapshot cannot be serialized has no fingerprint: the snapshot error is returned.
    pub fn fingerprint(&self) -> Result<Hash128, EngineError> {
        self.snapshot_bytes().map(|b| canon::hash128(&b))
    }

    // ---- events -----------------------------------------------------------------------------

    pub(crate) fn planet_id(&self) -> Option<we_core::id::PlanetId> {
        self.st.planet.as_ref().map(|p| p.planet_id)
    }

    pub(crate) fn push_event(&mut self, ev: Event) {
        if self.replaying {
            return;
        }
        self.events += 1;
        // A due snapshot holds the count at the row limit, which may be u64::MAX.
        self.rows_since_snapshot = self.rows_since_snapshot.saturating_add(1);
        self.record.add_events([ev]);
    }

    /// Appends a world-layer event at the current instant.
    pub(crate) fn emit(&mut self, ev: WorldEvent) {
        if self.replaying {
            return;
        }
        let scope = match ev.scene() {
            Some(s) => Scope::Scene(s),
            None => Scope::World,
        };
        match Event::new(self.st.now, scope, &ev) {
            Ok(e) => self.push_event(e),
            Err(err) => {
                let _ = self.st.gap("world.event.encode", err.to_string());
            }
        }
    }

    /// Whoever goes away or takes up work for his hands has left the work he attended (`ResidueRouter::cancel`),
    /// also when the world decided it for him. Runs in a replay too.
    fn note_left_work<'a>(&mut self, evs: impl Iterator<Item = &'a SimEvent>) {
        for ev in evs {
            let who = match ev {
                SimEvent::Arrived { who, .. } => *who,
                SimEvent::Action {
                    actor,
                    verb,
                    done: true,
                    ..
                } if we_sim::action::leaves_work(verb.as_str()) => *actor,
                SimEvent::PersonDied { who, .. } => ActorId::Person(*who),
                _ => continue,
            };
            self.acts_ext.router.cancel(who);
            if let Some(p) = who.person() {
                self.leave_work(p);
            }
        }
    }

    /// Appends world-state events. A replay appends none, but it still notes the things they moved, so
    /// that it brings the open scenes in step the same way, and it still counts them for the attended work, the
    /// accounts of the time lived without a decision and the news of the sessions.
    pub(crate) fn log_sim(&mut self, evs: Vec<SimEvent>) {
        self.note_moves(&evs);
        self.note_left_work(evs.iter());
        self.note_lived(evs.iter());
        let now = self.st.now;
        self.note_news(evs.iter().map(|e| (now, e)));
        if self.replaying || evs.is_empty() {
            return;
        }
        let (at, planet) = (self.st.now, self.planet_id());
        for ev in &evs {
            match we_sim::events::to_event(ev, at, planet, Scope::World) {
                Ok(e) => self.push_event(e),
                Err(err) => {
                    let _ = self.st.gap("world.event.encode", err.to_string());
                }
            }
        }
    }

    /// Appends world-state events, each at the instant it happened. A replay appends none but still counts them, as
    /// in `log_sim`.
    pub(crate) fn log_sim_at(&mut self, evs: Vec<(Instant, SimEvent)>) {
        self.note_left_work(evs.iter().map(|(_, e)| e));
        self.note_lived(evs.iter().map(|(_, e)| e));
        self.note_news(evs.iter().map(|(t, e)| (*t, e)));
        if self.replaying || evs.is_empty() {
            return;
        }
        let planet = self.planet_id();
        for (at, ev) in &evs {
            match we_sim::events::to_event(ev, *at, planet, Scope::World) {
                Ok(e) => self.push_event(e),
                Err(err) => {
                    let _ = self.st.gap("world.event.encode", err.to_string());
                }
            }
        }
    }

    pub(crate) fn gap(&mut self, code: &'static str, about: impl core::fmt::Display) {
        let ev = self.st.gap(code, about);
        self.log_sim(ev.into_iter().collect());
    }

    /// Logs the gaps the links noted in a scene (`Scene.diag`) since the last call: `logged` counts
    /// the rows already taken over. It is only a scan cursor and is not saved: `WorldState.gaps`
    /// (through `WorldState::report_gap`) keeps each gap to one row of the log. The subject leads with the link
    /// that noted the gap (w2 3.1: `scene_end: <link>: <msg>`), so equal texts of two links stay two
    /// gaps, each with its source.
    pub(crate) fn log_link_gaps(&mut self, s: &we_links::Scene, logged: &mut usize) {
        let evs: Vec<SimEvent> = s
            .diag
            .iter()
            .skip(*logged)
            .filter_map(|d| {
                let about = format!("{:?}: {}", d.link, d.subject);
                self.st
                    .report_gap(we_core::gap::Gap::owned(d.code.clone()).about(about))
            })
            .collect();
        *logged = s.diag.len();
        self.log_sim(evs);
    }

    /// Records gaps in the world, each once, and logs the new ones.
    pub(crate) fn report_gaps(&mut self, gaps: impl IntoIterator<Item = we_core::gap::Gap>) {
        let evs: Vec<SimEvent> = gaps
            .into_iter()
            .filter_map(|g| self.st.report_gap(g))
            .collect();
        self.log_sim(evs);
    }

    /// Commits pending rows; with `snapshot` also the state (kept = a save point). A failure
    /// marks the engine degraded (inputs are refused, see `degraded`); a success clears it.
    pub(crate) fn commit(&mut self, snapshot: bool, keep: bool) -> Result<EventSeq, EngineError> {
        if self.replaying {
            return Ok(self.record.head().seq);
        }
        if self.read_only {
            return Err(EngineError::Store(we_core::record::StoreError::ReadOnly(
                "engine opened read-only".into(),
            )));
        }
        match self.commit_rows(snapshot, keep) {
            Ok(seq) => {
                self.degraded = None;
                Ok(seq)
            }
            Err(e) => {
                self.degraded = Some(e.to_string());
                Err(e)
            }
        }
    }

    pub(super) fn commit_rows(
        &mut self,
        snapshot: bool,
        keep: bool,
    ) -> Result<EventSeq, EngineError> {
        let due = snapshot || self.rows_since_snapshot >= self.cfg.snapshot_every_rows;
        let snap = if due {
            Some(SnapshotWrite {
                bytes: self.snapshot_bytes()?,
                keep,
            })
        } else {
            None
        };
        if snap.is_none() && self.record.pending() == 0 {
            return Ok(self.record.head().seq);
        }
        let snapped = snap.is_some();
        // On failure the record restores its head and pending rows, so a later commit retries them.
        let head = self.record.commit(snap)?;
        if snapped {
            self.rows_since_snapshot = 0;
        }
        Ok(head.seq)
    }

    /// The commit that ends an input (a step of the loop, a submitted intent). A read-only
    /// engine runs in memory only (`open_read_only`): there is nothing to commit, by design.
    pub(crate) fn commit_input(&mut self) -> Result<(), String> {
        if self.read_only {
            return Ok(());
        }
        self.commit(false, false)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Refuses an input while the engine is degraded: first retries the failed commit; the input
    /// goes ahead only when that retry succeeds (requests/_external-review.md B3).
    pub(crate) fn refuse_if_degraded(&mut self) -> Result<(), String> {
        if self.degraded.is_none() {
            return Ok(());
        }
        self.commit(false, false)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Why the engine refuses inputs: the error of the last failed journal commit, until a
    /// commit succeeds (any input retries it first; `save_point` and `close` commit too).
    pub fn degraded(&self) -> Option<&str> {
        self.degraded.as_deref()
    }

    // ---- save points and rollback (w1 3.3, 3.32) ---------------------------------------------

    /// Commits a kept snapshot; returns the seq to roll back to. A world whose snapshot cannot
    /// be serialized has no save point: the snapshot error is returned and nothing is emitted.
    pub fn save_point(&mut self) -> Result<EventSeq, EngineError> {
        let fingerprint = self.fingerprint()?;
        self.emit(WorldEvent::SavePoint { fingerprint });
        self.commit(true, true)
    }

    /// Clean exit: commits pending rows and a current snapshot.
    pub fn close(&mut self) -> Result<EventSeq, EngineError> {
        self.commit(true, false)
    }

    /// Save points of the record, ascending.
    pub fn save_points(&self) -> Result<Vec<EventSeq>, StoreError> {
        self.record.save_points()
    }

    /// Loads a decoded snapshot (`Snapshot::decode` checks its format) into this engine
    /// (state, sessions, scenes); in-process controllers are lost. The place graphs are those the saved
    /// world was using, and nobody is moved: a refresh here would come earlier than in the world that ran
    /// on, and change its state and decisions.
    ///
    /// No laws are described after this: the caller has read those of the snapshot from the record
    /// (`Described::of_snapshot`) before anything was changed, and puts them in, with the matter oracle that runs under them
    /// (`matter_port`).
    pub(crate) fn load_snapshot(&mut self, snap: Snapshot) -> Result<(), String> {
        if snap.seed != self.seed || snap.spec != self.spec {
            return Err("snapshot of another world".to_string());
        }
        if snap.rosters != self.epochs() {
            let rosters = genesis::plan_rosters(self.seed, snap.rosters, &self.or)
                .map_err(|e| e.to_string())?;
            if !rosters.contains_key(&snap.info.home_site) {
                return Err(format!("no roster for the home {:?}", snap.info.home_site));
            }
            self.rosters = rosters;
        }
        self.st = snap.state;
        let model = self.derived.model.as_ref();
        we_sim::homes::lay_villages(&mut self.st, model.map(|m| &*m.planet));
        self.link = snap.link;
        self.scenes = snap.scenes.into_iter().map(|s| (s.id, s)).collect();
        for run in self.scenes.values_mut() {
            run.scene.told = self.or.told.clone();
        }
        self.sessions = snap
            .sessions
            .into_iter()
            .map(|s| (s.controller, s))
            .collect();
        self.watch = snap.watch.into_iter().collect();
        self.info = snap.info;
        self.next_controller = snap.next_controller;
        self.reported_dead = snap.reported_dead.into_iter().collect();
        self.ended = snap.ended;
        self.failures.clear();
        self.acts_ext = snap.acts_ext;
        self.thrown_at.clear();
        self.described = None;
        self.or.matter = None;
        self.seen = Default::default();
        self.scripted.clear();
        for s in self.sessions.values_mut() {
            s.scripted = false;
        }
        let graphs = snap.places.unwrap_or_else(|| self.graphs_of_state());
        self.use_graphs(graphs);
        Ok(())
    }
}

/// Version triple of this build (manifest of a save).
pub fn versions() -> Versions {
    Versions::current(data_hash())
}

/// `NameService::generator_hash` of the names service every world of this build runs on (s05 8.10,
/// `genesis::world_names`). It depends on neither seed, spec nor config, so a save can be checked
/// against it without opening the world.
pub fn names_generator() -> Result<Hash128, EngineError> {
    genesis::world_names()
        .generator_hash()
        .map_err(|e| EngineError::Snapshot(e.to_string()))
}

impl WorldEvent {
    /// The scene an event belongs to.
    pub fn scene(&self) -> Option<SceneId> {
        match self {
            WorldEvent::SceneOpened { scene, .. }
            | WorldEvent::ActorSeated { scene, .. }
            | WorldEvent::ActorAdmitted { scene, .. }
            | WorldEvent::AdmissionRefused { scene, .. }
            | WorldEvent::ActorLeft { scene, .. }
            | WorldEvent::MomentReady { scene, .. }
            | WorldEvent::MomentResolved { scene, .. }
            | WorldEvent::Utterance { scene, .. }
            | WorldEvent::Introduced { scene, .. }
            | WorldEvent::MoveFailed { scene, .. }
            | WorldEvent::Felt { scene, .. }
            | WorldEvent::BodyEvent { scene, .. }
            | WorldEvent::TieDeed { scene, .. }
            | WorldEvent::Salient { scene, .. }
            | WorldEvent::Beat { scene, .. }
            | WorldEvent::Ambient { scene, .. }
            | WorldEvent::Visitor { scene, .. }
            | WorldEvent::Fainted { scene, .. }
            | WorldEvent::SceneFailed { scene, .. }
            | WorldEvent::SceneClosed { scene, .. } => Some(*scene),
            _ => None,
        }
    }
}
