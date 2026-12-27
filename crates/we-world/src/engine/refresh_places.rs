use super::*;

impl<S: EventStore> Engine<S> {
    /// Open scenes in id order.
    pub fn open_scenes(&self) -> Vec<SceneId> {
        self.scenes.keys().copied().collect()
    }

    /// Replaces the link registry (w2 3.1) the scenes, their menus and the daily link point run
    /// on from now on; the default is `we_links::registry::standard()`, which genesis installed.
    /// The registry is code, not state: it is not saved, and `Engine::open` replays a save on
    /// the standard registry.
    pub fn set_links(&mut self, links: &'static LinkRegistry) {
        self.links = links;
    }

    pub(crate) fn snapshot_bytes(&self) -> Result<Vec<u8>, EngineError> {
        let names_generator = self
            .or
            .names
            .generator_hash()
            .map_err(|e| EngineError::Snapshot(e.to_string()))?;
        let snap = SnapshotRef {
            format: SNAPSHOT_FORMAT,
            seed: self.seed,
            names_generator,
            spec: &self.spec,
            cfg: &self.cfg,
            info: &self.info,
            roster: self.roster.epoch,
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

    /// Appends world-state events. A replay appends none, but it still notes the things they moved, so
    /// that it brings the open scenes in step the same way.
    pub(crate) fn log_sim(&mut self, evs: Vec<SimEvent>) {
        self.note_moves(&evs);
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

    /// Appends world-state events, each at the instant it happened.
    pub(crate) fn log_sim_at(&mut self, evs: Vec<(Instant, SimEvent)>) {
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

    pub(in super::super) fn commit_rows(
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

    // ---- place graphs -------------------------------------------------------------------------

    /// The place graphs of the sites with materialised people, as the state has them now.
    pub(in super::super) fn graphs_of_state(&self) -> BTreeMap<SiteId, SiteGraph> {
        let mut sites: BTreeSet<SiteId> = BTreeSet::new();
        for (_, p) in self.st.people.iter() {
            if p.core.alive {
                sites.insert(p.core.site);
            }
        }
        let mut graphs = BTreeMap::new();
        for site in sites {
            // Open water at the site: only what the model says ([NEW]: a port or a river tile).
            let water = self.derived.map.as_ref().is_some_and(|m| {
                m.settlements
                    .iter()
                    .any(|s| s.settlement_id == site && s.is_port)
            });
            graphs.insert(site, site_graph(&self.st, site, water));
        }
        graphs
    }

    /// Takes `graphs` into use, also as the road oracle (requests/we-sim.md item 28).
    pub(in super::super) fn use_graphs(&mut self, graphs: BTreeMap<SiteId, SiteGraph>) {
        let roads = we_sim::oracles::GraphRoads {
            graphs: graphs.iter().map(|(k, g)| (*k, g.graph.clone())).collect(),
            opts: Default::default(),
        };
        self.or.roads = Some(Arc::new(roads));
        self.graphs = graphs;
    }

    /// Rebuilds the place graphs from the state, takes them into use and puts people without a
    /// place at their home. Who has another home in the new graph is registered there and does not
    /// move (DECISIONS 65). This changes where people are, so it runs at fixed instants and inputs
    /// only, never at a load (`load_snapshot`).
    pub(crate) fn refresh_places(&mut self) {
        let graphs = self.graphs_of_state();
        let mut moves: Vec<(PersonId, PlaceId, Option<PlaceId>)> = Vec::new();
        for (pid, p) in self.st.people.iter() {
            if !p.core.alive {
                continue;
            }
            let Some(g) = graphs.get(&p.core.site) else {
                continue;
            };
            let home = g.home_of.get(&pid).copied();
            let here = self.st.whereabouts.place_of(ActorId::Person(pid));
            let known = here.is_some_and(|h| g.place(h).is_some());
            if !known || p.ext.home != home {
                moves.push((pid, home.unwrap_or(g.street), home));
            }
        }
        for (pid, at, home) in moves {
            let Some(g) = self
                .st
                .people
                .get(pid)
                .and_then(|p| graphs.get(&p.core.site))
            else {
                continue;
            };
            // The home of the graph used until now: `ext.home` names a later one after two losses.
            let registered = self
                .graphs
                .get(&g.graph.settlement)
                .and_then(|old| old.home_of.get(&pid))
                .copied();
            // Another home in the new graph is no movement, so this comes before `put`.
            we_sim::hazards::register_home(&mut self.st, pid, registered, home, |h| {
                g.place(h).is_some()
            });
            let here = self.st.whereabouts.place_of(ActorId::Person(pid));
            if !here.is_some_and(|h| g.place(h).is_some()) {
                put(&mut self.st, ActorId::Person(pid), at);
            }
            if let Some(job) = self
                .st
                .people
                .get_mut(pid)
                .and_then(|p| p.econ.job.as_mut())
            {
                if job.place.is_none() {
                    job.place = g.work_of.get(&pid).copied();
                }
            }
        }
        self.use_graphs(graphs);
    }

    /// The place of a person and the graph it belongs to.
    pub(crate) fn place_of(&self, pid: PersonId) -> Option<(&SiteGraph, PlaceId)> {
        let p = self.st.people.get(pid)?;
        let g = self.graphs.get(&p.core.site)?;
        let here = self
            .st
            .whereabouts
            .place_of(ActorId::Person(pid))
            .filter(|h| g.place(*h).is_some())
            .unwrap_or(g.street);
        Some((g, here))
    }

    // ---- tiers --------------------------------------------------------------------------------

    /// The focus set (ARCHITECTURE.md 7.3): sites of controlled persons and the watch points.
    pub(crate) fn focus(&self) -> BTreeSet<SiteId> {
        let mut f = self.watch.clone();
        for s in self.sessions.values() {
            if let Some(p) = self.st.people.get(s.person) {
                if p.core.alive {
                    f.insert(p.core.site);
                }
            }
        }
        f
    }

    /// Re-evaluates the tier of every site (`retier`) and materialises the residents near the observers.
    pub(crate) fn reassign_lod(&mut self) {
        self.retier();
        self.materialise_near_observed();
    }

    /// Focus sites are Active, the others Background. Statistical sites stay Statistical until they enter
    /// the focus (ARCHITECTURE.md 7.3). What such a site missed, the local hazards of its yearly steps
    /// (`hazards_to_cursor`) and the days since the last of them, is settled at once, by the people who
    /// lived it: whoever is materialised after this did not.
    pub(crate) fn retier(&mut self) {
        let focus = self.focus();
        let plan: Vec<(SiteId, Lod)> = self
            .st
            .sites
            .iter()
            .filter_map(|(id, s)| {
                let want = if focus.contains(&id) {
                    Lod::Active
                } else if s.lod == Lod::Statistical {
                    Lod::Statistical
                } else {
                    Lod::Background
                };
                (want != s.lod).then_some((id, want))
            })
            .collect();
        let back: Vec<SiteId> = plan
            .iter()
            .map(|(site, _)| *site)
            .filter(|site| {
                self.st
                    .sites
                    .get(*site)
                    .is_some_and(|s| s.lod == Lod::Statistical)
            })
            .collect();
        for (site, lod) in plan {
            self.set_lod(site, lod);
        }
        if !back.is_empty() {
            self.refresh_places();
            let before = self.links_day();
            let mut past = self.hazards_to_cursor(&back);
            past.extend(we_sim::daily::settle_missed(&mut self.st, &self.or));
            past.sort_by_key(|(t, _)| *t);
            self.log_sim_at(past);
            self.clock_moved(before);
        }
    }

    /// \[NEW\] (DECISIONS 60) Brings the local hazards of `sites` up to their cursors (`daily_done`). The
    /// yearly step of a Statistical site moves the cursor and not the hazard ledger, and the next daily
    /// pass applies every day the ledger is behind to whoever lives there by then. A skip that ends
    /// before the next local midnight leaves no missed day to do that in time. A ledger that was never
    /// stepped starts with the day of its first pass and has nothing to catch up.
    pub(in super::super) fn hazards_to_cursor(
        &mut self,
        sites: &[SiteId],
    ) -> Vec<(Instant, SimEvent)> {
        let mut out = Vec::new();
        for site in sites {
            let Some(s) = self.st.sites.get(*site) else {
                continue;
            };
            let at = s.daily_done;
            // the local day that ended at the cursor
            let day = we_core::time::LocalDay(s.clock(self.st.epoch).local(at).day.0 - 1);
            if s.hazards.state.day.is_some_and(|last| last < day.0) {
                let ev = we_sim::hazards::local_day(&mut self.st, &self.or, *site, day, at);
                out.extend(ev.into_iter().map(|e| (at, e)));
            }
        }
        out
    }

    /// \[NEW\] (goldens:G6, DECISIONS 60) The return from a far skip: a new generation of residents fills the
    /// home settlement around those who still live there. The deaths of the skip must be settled.
    pub(in super::super) fn next_generation(&mut self) {
        let epoch = genesis::next_epoch(self.roster.epoch, &self.st, self.roster.site, self.st.now);
        let planned = genesis::roster(self.seed, &self.spec, &self.cfg, &self.derived, epoch);
        self.take_generation(epoch.generation, planned);
    }

    /// Takes a planned generation into use. One that cannot be planned is a gap in the log: the roster
    /// stays that of the generation before, of which only those are still materialised whose life span has
    /// not ended, so nobody dead comes back and the settlement may stay empty.
    pub(in super::super) fn take_generation(
        &mut self,
        generation: u32,
        planned: Result<genesis::Roster, GenesisError>,
    ) {
        match planned {
            Ok(roster) => self.roster = roster,
            Err(e) => self.gap(
                "world.residents.generation",
                format!("generation {generation}: {e}"),
            ),
        }
    }

    /// Materialises the roster households near the observed agents (owner decision 10, w1 8.5):
    /// a watched home settlement observes the genesis household, a controlled resident its own
    /// household; every household within `genesis::RESIDENT_WINDOW` roster positions of one of
    /// them is added. Materialised residents stay (they only become unobserved).
    pub(crate) fn materialise_near_observed(&mut self) {
        let site = self.roster.site;
        let mut anchors = BTreeSet::new();
        if self.watch.contains(&site) {
            anchors.insert(0);
        }
        for s in self.sessions.values() {
            if let Some(p) = self.st.people.get(s.person) {
                if p.core.alive && p.core.site == site {
                    anchors.insert(self.roster.position(&p.core.natural));
                }
            }
        }
        let now = self.st.now;
        let mut events = Vec::new();
        let mut new = BTreeSet::new();
        for i in self.roster.near(&anchors) {
            match genesis::materialise_household(
                &mut self.st,
                &self.or,
                &self.roster,
                i,
                now,
                &mut events,
            ) {
                Ok(ids) => new.extend(ids),
                Err(e) => {
                    if let Some(g) = self
                        .st
                        .gap("world.residents.materialise", format!("household {i}:{e}"))
                    {
                        events.push(g);
                    }
                }
            }
        }
        if !new.is_empty() {
            genesis::settle_new(&mut self.st, &self.or, &self.derived, &new, &mut events);
        }
        self.log_sim(events);
    }

    pub(crate) fn set_lod(&mut self, site: SiteId, lod: Lod) {
        match self.st.set_site_lod(site, lod) {
            Ok(ev) => {
                self.log_sim(ev);
                self.emit(WorldEvent::SiteLod { site, lod });
            }
            Err(e) => self.gap("world.lod", format!("{site:?}:{e}")),
        }
    }
}
