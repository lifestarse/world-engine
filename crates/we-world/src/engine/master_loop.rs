//! Runs the world clock and long skips, and keeps the links, watched sites, tiers, place graphs and residents; lists the open scenes.

use super::*;

impl<S: EventStore> Engine<S> {
    /// Adds or removes a watch point; a watched site is Active (ARCHITECTURE.md 9.3 `watch`).
    /// Refused while the engine is degraded (`EngineError::Commit`).
    pub fn watch(&mut self, site: SiteId, on: bool) -> Result<(), EngineError> {
        self.refuse_if_degraded().map_err(EngineError::Commit)?;
        if !self.st.sites.contains(site) {
            return Ok(());
        }
        let changed = if on {
            self.watch.insert(site)
        } else {
            self.watch.remove(&site)
        };
        if changed {
            self.emit(WorldEvent::Watch { site, on });
            self.reassign_lod();
            self.refresh_places();
            // The residents it brought in may stand beside a controller who is asked next.
            self.bodies_to_clock();
        }
        Ok(())
    }

    // ---- the master loop ----------------------------------------------------------------------

    /// Moves the world clock by `span` (ARCHITECTURE.md 7.2, 9.3-9.4): runs to the end, and every
    /// decision an external controller would have to make on the way is deferred to the NPC policy
    /// (`StepReport.deferred` counts them). Stops early only when a controlled person dies or the
    /// world ends. Use `run_until_decision` to stop at the first decision instead.
    /// `Err(EngineError::Commit)` when the journal commit at its end fails or the engine is
    /// degraded by an earlier failed commit that still cannot be retried. Any other engine error
    /// on the way (a scene whose fingerprint cannot be computed) is returned too; see `run_mode`
    /// for the state it leaves.
    pub fn advance(&mut self, span: Span) -> Result<StepReport, EngineError> {
        let target = self
            .st
            .now
            .saturating_add(if span.is_negative() { Span::ZERO } else { span });
        self.run_mode(target, true, true)
    }

    /// Like `advance`, but stops with `NeedDecision` as soon as an external controller has to
    /// decide (nothing is deferred).
    pub fn run_until_decision(&mut self, span: Span) -> Result<StepReport, EngineError> {
        let target = self
            .st
            .now
            .saturating_add(if span.is_negative() { Span::ZERO } else { span });
        self.run_mode(target, true, false)
    }

    /// One slice of the master loop: at most `budget`, at most up to the next fixed instant.
    pub fn step(&mut self, budget: Span) -> Result<StepReport, EngineError> {
        let target = self.st.now.saturating_add(if budget.is_negative() {
            Span::ZERO
        } else {
            budget
        });
        self.run(target, false)
    }

    pub(crate) fn run(&mut self, target: Instant, many: bool) -> Result<StepReport, EngineError> {
        self.run_mode(target, many, false)
    }

    /// Defers every waiting external controller, in id order; the number deferred. The world
    /// settles after each, as the replay of each `Deferred` row does: the moments of two scenes
    /// due at one instant are resolved in the same order in both.
    pub(super) fn defer_waiting(&mut self) -> Result<u64, EngineError> {
        let mut n = 0;
        for c in self.waiting() {
            // A moment resolved for an earlier one can have taken this decision away.
            if !self.sessions.get(&c).is_some_and(|s| self.needs_decision(s)) {
                continue;
            }
            self.defer_inner(c);
            self.settle()?;
            n += 1;
        }
        Ok(n)
    }

    /// The loop behind `advance`, `run_until_decision` and `step`. Refused while the engine is
    /// degraded, and with `EngineError::SpanTooLong` for more than `MAX_RUN_YEARS` at once, before anything
    /// is changed; a failed commit at its end is `EngineError::Commit` (the world moved in memory,
    /// its rows stay pending and the engine is degraded). Any other engine error inside the loop
    /// stops it where it happened and is returned as is: nothing more is emitted or committed, so
    /// the journal ends at the last good commit and the world in memory is part-way through the
    /// failed slice (reopen it from its store).
    pub(crate) fn run_mode(
        &mut self,
        target: Instant,
        many: bool,
        defer: bool,
    ) -> Result<StepReport, EngineError> {
        self.refuse_if_degraded().map_err(EngineError::Commit)?;
        let ev0 = self.events;
        let start = self.st.now;
        let minutes = target.since(start).as_minutes_floor();
        if many && !self.replaying && minutes > MAX_RUN_YEARS * MINUTES_PER_YEAR {
            return Err(EngineError::SpanTooLong { max_years: MAX_RUN_YEARS });
        }
        let mut deferred = 0u64;
        // Whether the run changed the world without moving the clock (see `Advanced` below).
        let mut changed = false;
        if defer {
            changed |= self.settle()?;
            deferred += self.defer_waiting()?;
        }
        if many
            && !self.replaying
            && minutes > self.cfg.skip_threshold_days * STD_DAY_MINUTES
            && !self.any_waiting_or_scripted()
        {
            self.long_skip(target)?;
        }
        let stopped = loop {
            if self.ended {
                break StopReason::WorldEnded;
            }
            changed |= self.settle()?;
            if let Some(c) = self.next_dead() {
                changed = true;
                break StopReason::ControlledPersonDied(c);
            }
            if !self.waiting().is_empty() {
                if !defer {
                    break StopReason::NeedDecision;
                }
                let n = self.defer_waiting()?;
                deferred += n;
                // A controller that is still waiting after a deferral cannot be driven: stop.
                if n == 0 || !self.waiting().is_empty() {
                    break StopReason::NeedDecision;
                }
            }
            if self.st.now >= target {
                break StopReason::BudgetSpent;
            }
            let next = self.next_instant(target);
            self.advance_world(next);
            self.grid_hooks(next);
            if !many {
                self.settle()?;
                break if self.waiting().is_empty() {
                    StopReason::BudgetSpent
                } else {
                    StopReason::NeedDecision
                };
            }
        };
        // A run that did not move the clock is logged too when it changed the world (due scene
        // moments, expired deferrals, scripted controllers, a deferral, a death report): replay
        // has to run it at the same place among the inputs. A run that did nothing is not.
        if self.st.now > start || changed || deferred > 0 {
            let to = self.st.now;
            self.emit(WorldEvent::Advanced { to });
        }
        self.commit_input().map_err(EngineError::Commit)?;
        Ok(StepReport {
            now: self.st.now,
            stopped,
            events: self.events - ev0,
            waiting: self.waiting(),
            deferred,
            failed: self.take_failures(),
        })
    }

    /// The scene failures nobody was told of yet, each handed out once. A `StepReport` takes them
    /// itself; `defer`, `wait` and `submit` can stop a scene too and return no report, so their
    /// caller asks here (or finds them in the next report).
    pub fn take_failures(&mut self) -> Vec<SceneFailure> {
        std::mem::take(&mut self.failures)
    }

    /// The next fixed instant after now, not beyond `target`.
    pub(super) fn next_instant(&self, target: Instant) -> Instant {
        let now = self.st.now;
        let grid = if self.cfg.auto_scenes || self.cfg.scene.day_scenes {
            60
        } else {
            STD_DAY_MINUTES
        };
        let mut next = target.min(next_on_grid(now, grid));
        // A deferred family effect lands at its own instant, not at the next grid point.
        if let Some(due) = self.acts_ext.router.next_due() {
            let t = crate::dispatch::due_instant(due);
            if t > now && t < next {
                next = t;
            }
        }
        for s in self.scenes.values() {
            let t = s.next_time();
            if t > now && t < next {
                next = t;
            }
        }
        for s in self.sessions.values() {
            if let Some(t) = s.defer_until {
                if t > now && t < next {
                    next = t;
                }
            }
            // A controlled person becomes free: a decision point of the daily mode.
            if let Some(p) = self.st.people.get(s.person) {
                let free = Instant::at_minute(p.plan.busy_until);
                if !s.autopilot && p.scene_held.is_none() && free > now && free < next {
                    next = free;
                }
            }
        }
        next
    }

    /// Runs the world layer up to `until` (people in scenes are held by their scene).
    pub(super) fn advance_world(&mut self, until: Instant) {
        let before = self.links_day();
        let mut exec = we_sim::ports::LocalExecutor;
        match we_sim::daily::advance_timed(&mut self.st, &self.or, &mut exec, until) {
            Ok(ev) => self.log_sim_at(ev),
            Err(e) => {
                self.gap("world.advance.failed", e.to_string());
                self.ended = true;
            }
        }
        if self.st.now < until && !self.ended {
            // The world layer never leaves the clock behind; if it did, time itself ended.
            self.gap("world.advance.short", format!("{:?}", self.st.now));
            self.ended = true;
        }
        self.clock_moved(before);
    }

    /// The facade work owed whenever the world layer has moved the clock: the deferred family effects
    /// whose time has come (the passive phase of an act) and the links daily of the local days begun
    /// since `before`, the `links_day` of the moment before the move.
    pub(super) fn clock_moved(&mut self, before: Option<we_core::time::LocalDay>) {
        self.residue_due();
        if self.ended {
            return;
        }
        if let Some(day) = self.links_day().filter(|d| before.is_none_or(|b| *d > b)) {
            let mut w = we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            if let Err(err) = self.links.daily(&mut w, day.0) {
                self.gap("world.links.daily", format!("{err:?}"));
            }
        }
    }

    /// The local day the links daily belongs to (w1 7.4: one `LocalDay` per settlement): the
    /// latest local day whose start the we-sim daily pipeline has reached in any settlement
    /// (the `daily_done` cursor, on the site's own solar clock). The link data are one store for
    /// the world, so the links daily runs once per local day, when the first settlement enters
    /// it; the registry's monotone cursor catches up skipped days. None without settlements.
    pub(super) fn links_day(&self) -> Option<we_core::time::LocalDay> {
        self.st
            .sites
            .values()
            .map(|s| s.clock(self.st.epoch).local(s.daily_done).day)
            .max()
    }

    /// Facade work bound to the fixed grid: hourly scene checks, daily tiers and places (the
    /// links daily follows the settlements' local days, in `advance_world`).
    pub(super) fn grid_hooks(&mut self, at: Instant) {
        if at.ms_in_minute() != 0 {
            return;
        }
        let m = at.minute().0;
        if m.rem_euclid(STD_DAY_MINUTES) == 0 {
            let day = m.div_euclid(STD_DAY_MINUTES);
            self.acts_day(at, day, day - 1);
            self.reassign_lod();
            self.refresh_places();
        }
        if self.cfg.auto_scenes && m.rem_euclid(60) == 0 {
            self.auto_scenes();
        }
        if self.cfg.scene.day_scenes && m.rem_euclid(60) == 0 {
            self.day_scenes();
        }
    }

    /// A long skip (ARCHITECTURE.md 7.2): scenes close, every site is demoted for the skip and
    /// the focus is promoted again at the end; detail inside the skip is folded. The day upkeep of the
    /// acts store is brought up to the last midnight of the skip, once, at its end (DECISIONS 49).
    ///
    /// Folded days and the days after them run hazards and the economy, which read the homes of the
    /// place graphs (`ext.home`: who a hazard finds in which building, who shares a purse). So the
    /// graphs are brought up to date at the start of the skip, right after its fold (no standard
    /// midnight in general), at every later standard midnight, as in the master loop, and at the end of
    /// the skip: who lost a home before or in the skip is judged at the new one from the next of these
    /// on (DECISIONS 29). Inside the fold they stay as they are; its hazards find a home taken since by
    /// themselves (`we_sim::hazards`). The fold comes first and by itself, because its end depends on
    /// the end of the skip and not on that of a slice. It moves the clock, with `max_catchup_days` 0 up
    /// to the target itself, so the facade work it owes is done at its end (`clock_moved`) and does not
    /// wait for a slice that may not come. A far skip has no daily pipeline: every site is Statistical and
    /// settles its timeline years (`we_sim::daily`: polity, cataclysms, population). It runs in one piece
    /// and refreshes the graphs only at its end. There the sites in focus settle the local
    /// hazards of the last days of these years and what is left of their last year as missed days
    /// (`retier`), and then a new generation of residents fills the places of the dead
    /// (`next_generation`); a site out of focus stays Statistical.
    pub(crate) fn long_skip(&mut self, target: Instant) -> Result<(), EngineError> {
        let from = self.st.now;
        let far = target.since(from).as_minutes_floor()
            > self
                .cfg
                .far_threshold_years
                .saturating_mul(MINUTES_PER_YEAR);
        self.emit(WorldEvent::LongSkip {
            from,
            to: target,
            far,
        });
        let open: Vec<SceneId> = self.scenes.keys().copied().collect();
        for id in open {
            self.close_scene(id, "skip", None)?;
        }
        let lod = if far {
            Lod::Statistical
        } else {
            Lod::Background
        };
        let sites: Vec<SiteId> = self
            .st
            .sites
            .iter()
            .filter(|(_, s)| s.lod != lod && (far || s.lod != Lod::Statistical))
            .map(|(id, _)| id)
            .collect();
        for s in sites {
            self.set_lod(s, lod);
        }
        if far {
            self.advance_world(target);
            if !self.ended {
                self.retier();
                self.next_generation();
            }
        } else {
            self.refresh_places();
            let before = self.links_day();
            let folded = we_sim::daily::fold_timed(&mut self.st, &self.or, target);
            self.log_sim_at(folded);
            if self.st.now > from {
                self.clock_moved(before);
            }
            while !self.ended && self.st.now < target {
                self.refresh_places();
                self.advance_world(target.min(next_on_grid(self.st.now, STD_DAY_MINUTES)));
            }
        }
        // The day boundary of the acts store, as `grid_hooks` runs it at every midnight. Here it runs once, for
        // the last midnight passed: the families catch up the days before it, so what is done after the
        // skip finds the plots, fires and traces of its own day. The acts in the log were done before the
        // skip, on the day it began.
        let day = self.st.now.minute().0.div_euclid(STD_DAY_MINUTES);
        let began = from.minute().0.div_euclid(STD_DAY_MINUTES);
        if day > began {
            self.acts_day(Instant::at_minute(day * STD_DAY_MINUTES), day, began);
        }
        self.reassign_lod();
        self.refresh_places();
        Ok(())
    }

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

    // ---- place graphs -------------------------------------------------------------------------

    /// The place graphs of the sites with materialised people, as the state has them now.
    pub(super) fn graphs_of_state(&self) -> BTreeMap<SiteId, SiteGraph> {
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
    pub(super) fn use_graphs(&mut self, graphs: BTreeMap<SiteId, SiteGraph>) {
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
            let Some(g) = self.st.people.get(pid).and_then(|p| graphs.get(&p.core.site)) else {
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
            if let Some(job) = self.st.people.get_mut(pid).and_then(|p| p.econ.job.as_mut()) {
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
            .filter(|site| self.st.sites.get(*site).is_some_and(|s| s.lod == Lod::Statistical))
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
    pub(super) fn hazards_to_cursor(&mut self, sites: &[SiteId]) -> Vec<(Instant, SimEvent)> {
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
    pub(super) fn next_generation(&mut self) {
        let epoch = genesis::next_epoch(self.roster.epoch, &self.st, self.roster.site, self.st.now);
        let planned = genesis::roster(self.seed, &self.spec, &self.cfg, &self.derived, epoch);
        self.take_generation(epoch.generation, planned);
    }

    /// Takes a planned generation into use. One that cannot be planned is a gap in the log: the roster
    /// stays that of the generation before, of which only those are still materialised whose life span has
    /// not ended, so nobody dead comes back and the settlement may stay empty.
    pub(super) fn take_generation(&mut self, generation: u32, planned: Result<genesis::Roster, GenesisError>) {
        match planned {
            Ok(roster) => self.roster = roster,
            Err(e) => self.gap("world.residents.generation", format!("generation {generation}: {e}")),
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
            match genesis::materialise_household(&mut self.st, &self.or, &self.roster, i, now, &mut events) {
                Ok(ids) => new.extend(ids),
                Err(e) => {
                    if let Some(g) = self.st.gap("world.residents.materialise", format!("household {i}:{e}")) {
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

/// The first instant after `now` on the grid of every `grid` standard minutes.
pub(super) fn next_on_grid(now: Instant, grid: i64) -> Instant {
    let m = now.minute().0;
    Instant::at_minute(m.div_euclid(grid).saturating_add(1).saturating_mul(grid))
}

/// Moves an actor to a place at once, now (the registry's `place` is for first placement only).
pub(crate) fn put(st: &mut WorldState, a: ActorId, to: PlaceId) -> bool {
    st.whereabouts.relocate(a, to, None, st.now);
    st.whereabouts.place_of(a) == Some(to)
}

