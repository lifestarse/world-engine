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
    pub(in super::super) fn defer_waiting(&mut self) -> Result<u64, EngineError> {
        let mut n = 0;
        for c in self.waiting() {
            // A moment resolved for an earlier one can have taken this decision away.
            if !self
                .sessions
                .get(&c)
                .is_some_and(|s| self.needs_decision(s))
            {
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
            return Err(EngineError::SpanTooLong {
                max_years: MAX_RUN_YEARS,
            });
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
    pub(in super::super) fn next_instant(&self, target: Instant) -> Instant {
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
    pub(in super::super) fn advance_world(&mut self, until: Instant) {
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
    pub(in super::super) fn clock_moved(&mut self, before: Option<we_core::time::LocalDay>) {
        self.residue_due();
        if self.ended {
            return;
        }
        if let Some(day) = self.links_day().filter(|d| before.is_none_or(|b| *d > b)) {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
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
    pub(in super::super) fn links_day(&self) -> Option<we_core::time::LocalDay> {
        self.st
            .sites
            .values()
            .map(|s| s.clock(self.st.epoch).local(s.daily_done).day)
            .max()
    }

    /// Facade work bound to the fixed grid: hourly scene checks, daily tiers and places (the
    /// links daily follows the settlements' local days, in `advance_world`).
    pub(in super::super) fn grid_hooks(&mut self, at: Instant) {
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
    pub(crate) fn load_snapshot(&mut self, snap: Snapshot) -> Result<(), String> {
        if snap.seed != self.seed || snap.spec != self.spec {
            return Err("snapshot of another world".to_string());
        }
        if snap.roster != self.roster.epoch {
            self.roster =
                genesis::roster(self.seed, &self.spec, &self.cfg, &self.derived, snap.roster)
                    .map_err(|e| e.to_string())?;
        }
        self.st = snap.state;
        self.link = snap.link;
        self.scenes = snap.scenes.into_iter().map(|s| (s.id, s)).collect();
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
        self.scripted.clear();
        for s in self.sessions.values_mut() {
            s.scripted = false;
        }
        let graphs = snap.places.unwrap_or_else(|| self.graphs_of_state());
        self.use_graphs(graphs);
        Ok(())
    }
}

/// The first instant after `now` on the grid of every `grid` standard minutes.
pub(in super::super) fn next_on_grid(now: Instant, grid: i64) -> Instant {
    let m = now.minute().0;
    Instant::at_minute(m.div_euclid(grid).saturating_add(1).saturating_mul(grid))
}

/// Moves an actor to a place at once, now (the registry's `place` is for first placement only).
pub(crate) fn put(st: &mut WorldState, a: ActorId, to: PlaceId) -> bool {
    st.whereabouts.relocate(a, to, None, st.now);
    st.whereabouts.place_of(a) == Some(to)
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
