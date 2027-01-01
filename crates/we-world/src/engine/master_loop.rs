//! Runs the world clock and long skips, and keeps the links, watched sites, tiers, place graphs and residents; lists the open scenes.

use super::*;

/// \[A\] In a long skip the ground and the herds have the hours of so many days at once: no crop waits longer for its
/// reapers, and an udder holds the milk of one day.
const TENDED_DAYS: i64 = 1;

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
            self.commit_input().map_err(EngineError::Commit)?;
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
        // The same for both ways to run: `defer` changes who answers, not whether the days are lived.
        if many
            && !self.replaying
            && minutes > self.cfg.skip_threshold_days * STD_DAY_MINUTES
            && !self.bars_long_skip()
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
            let left = self.st.now;
            let beside = self.company();
            if self.advance_world(next) && !self.ended {
                // Somebody came to another settlement: it is in focus and has its graph before he is asked there.
                self.reassign_lod();
                self.refresh_places();
            }
            self.comings(beside);
            self.law_falls_due(left);
            self.grid_hooks(next);
            if !many {
                // The replay of the `Advanced` row runs with `many` and meets the end and a death at the head of its
                // loop; the live step meets them too.
                if self.ended {
                    break StopReason::WorldEnded;
                }
                self.settle()?;
                if let Some(c) = self.next_dead() {
                    break StopReason::ControlledPersonDied(c);
                }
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
        // Who draws the world does not wait for the disk to sync a step: it is written, and a killed program loses
        // nothing. What a controller put in is synced before the answer, and with it all steps before.
        self.record.store_mut().write_behind(self.ahead.is_some());
        let written = self.commit_input();
        self.record.store_mut().write_behind(false);
        written.map_err(EngineError::Commit)?;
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

    /// \[NEW\] The whole minute in which the next step of an open law case falls due after `after`, and its settlements.
    fn law_due(&self, after: Instant) -> Option<(Instant, Vec<SiteId>)> {
        let open: BTreeSet<SiteId> = self
            .st
            .society
            .cases
            .iter()
            .filter(|c| !c.closed)
            .map(|c| c.site)
            .collect();
        let mut out: Option<(Instant, Vec<SiteId>)> = None;
        for site in open {
            let Some(due) = we_sim::law::next_due(&self.st, &self.or, site, after) else {
                continue;
            };
            let at = Instant::at_minute(due.minute().0 + i64::from(due.ms_in_minute() != 0));
            match &mut out {
                Some((t, sites)) if *t == at => sites.push(site),
                Some((t, _)) if *t < at => {}
                _ => out = Some((at, vec![site])),
            }
        }
        out
    }

    /// \[NEW\] The report is made and the guard comes when they are due, not at the next midnight: the steps that fell due
    /// since `from`.
    fn law_falls_due(&mut self, from: Instant) {
        let now = self.st.now;
        let Some((_, sites)) = self.law_due(from).filter(|(t, _)| *t <= now) else {
            return;
        };
        for site in sites {
            let rows = {
                let mut w =
                    we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
                we_links::knowledge::law_step(&mut w, site, now)
            };
            self.log_sim(rows);
        }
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
        // The end of a long act: he is busy until then.
        for p in self.st.acts.procs_of(None, None, true) {
            let p = p.actor.person().and_then(|p| self.st.people.get(p));
            let ends = p.filter(|p| p.scene_held.is_none());
            let ends = ends.map(|p| Instant::at_minute(p.plan.busy_until));
            if let Some(t) = ends.filter(|t| *t > now) {
                next = next.min(t);
            }
        }
        // Every arrival is a fixed instant, also that of a person on autopilot.
        if let Some(t) = we_sim::daily::road::next_arrival(&self.st, now) {
            next = next.min(t);
        }
        for s in self.scenes.values() {
            let t = s.next_time();
            if t > now && t < next {
                next = t;
            }
        }
        // The law comes when its step is due.
        if let Some((t, _)) = self.law_due(now) {
            next = next.min(t);
        }
        // Who is busy while he or the one he cares for bleeds is looked at every minute, like who lies unconscious.
        if !self.bleeding_while_busy().is_empty() || !self.cared_for().is_empty() {
            next = next.min(Instant::at_minute(now.minute().0 + 1));
        }
        for s in self.sessions.values() {
            if let Some(t) = s.defer_until {
                if t > now && t < next {
                    next = t;
                }
            }
            // Who only waits is met at the minute somebody can come to him or speak to him.
            if s.waiting && !s.by_npc() && !s.died {
                if let Some(t) = we_sim::agents::next_call(&self.st, s.person, now) {
                    next = next.min(t);
                }
            }
            // A controlled person becomes free: a decision point of the daily mode.
            if let Some(p) = self.st.people.get(s.person) {
                let free = Instant::at_minute(p.plan.busy_until);
                if !s.by_npc() && p.scene_held.is_none() && free > now && free < next {
                    next = free;
                }
            }
            // Due but unconscious: looked at again every minute, so that he is asked in the minute he comes to.
            if self.due_daily(s) && !self.needs_decision(s) {
                next = next.min(Instant::at_minute(now.minute().0 + 1));
            }
            // A hazard, or the pass at local midnight, can frighten who is busy: he is asked in that minute.
            if let Some(p) = self
                .st
                .people
                .get(s.person)
                .filter(|p| p.core.alive && p.scene_held.is_none())
            {
                if !s.by_npc() && !s.died {
                    if let Some(t) = we_sim::hazards::next_stop(&self.st, p.core.site, now) {
                        next = next.min(t);
                    }
                }
            }
        }
        next
    }

    /// Runs the world layer up to `until` (people in scenes are held by their scene). True when somebody came to
    /// the end of a journey: his settlement may have no graph and no tier for him yet.
    pub(super) fn advance_world(&mut self, until: Instant) -> bool {
        let before = self.links_day();
        let mut exec = we_sim::ports::LocalExecutor;
        let mut arrived = false;
        match we_sim::daily::advance_timed(&mut self.st, &self.or, &mut exec, until) {
            Ok(ev) => {
                arrived = ev
                    .iter()
                    .any(|(_, e)| matches!(e, SimEvent::JourneyEnded { .. }));
                self.log_sim_at(ev);
            }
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
        arrived
    }

    /// The facade work owed whenever the world layer has moved the clock: the ground the hazards struck, the fires, the
    /// deferred family effects whose time has come (the passive phase of an act) and the links daily of the
    /// local days begun since `before`, the `links_day` of the moment before the move.
    pub(super) fn clock_moved(&mut self, before: Option<we_core::time::LocalDay>) {
        // What was worked out for a look belongs to the instant of the look.
        self.seen = Default::default();
        self.ground_struck();
        // The fires burn up to now before anything is done to them.
        self.burn_fires(self.st.now);
        self.hearths_near();
        if self.matter_book().is_some() {
            for body in we_sim::burial::burnt_pyres(&self.st) {
                self.bring_item(body, self.st.now);
            }
        }
        // The long acts come to now, before what they held back for their end lands.
        self.daily_acts();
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

    /// \[NEW\] Where a controlled person is at home the hearth burns as a real fire: he sees it, feeds it and cooks on it.
    fn hearths_near(&mut self) {
        let who: BTreeSet<PersonId> = self.sessions.values().map(|s| s.person).collect();
        let homes: BTreeSet<PlaceId> = who.into_iter().filter_map(|p| self.here_now(p)).collect();
        for home in homes {
            let now = self.st.now;
            we_sim::fires::hearth_out(&mut self.st, &self.or, home, now);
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
            self.bring_the_dead();
        }
        if m.rem_euclid(60) == 0 {
            self.wild_hour();
        }
        if self.cfg.auto_scenes && m.rem_euclid(60) == 0 {
            self.auto_scenes();
        }
        if self.cfg.scene.day_scenes && m.rem_euclid(60) == 0 {
            self.day_scenes();
        }
    }

    /// The remains that lie open in the settlements in focus are brought up from time to time, so that a look at old ones
    /// has little left to work out (`milestones`). Only at instants the log knows: a standard midnight, the end of a skip.
    fn bring_the_dead(&mut self) {
        let sites: Vec<SiteId> = self
            .st
            .sites
            .iter()
            .filter(|(_, s)| s.lod >= Lod::Active)
            .map(|(id, _)| id)
            .collect();
        self.milestones(&sites);
    }

    /// \[NEW\] Whether a skip of this length is far: every site is Statistical for it. Nobody lives such a skip as a
    /// character (`bars_long_skip`). Days are lived one by one only as far back as the world layer catches days up; a
    /// longer skip that lived them all took far more time than one of twice its length. Without a catch-up horizon the
    /// threshold of the years stands alone. The time that goes by counts, not how often the sun rises in it: a year is lived
    /// on a planet of short days too.
    pub(crate) fn is_far(&self, skip: Span) -> bool {
        let years = self
            .cfg
            .far_threshold_years
            .saturating_mul(MINUTES_PER_YEAR);
        let caught_up = i64::from(self.or.cfg.max_catchup_days).saturating_mul(STD_DAY_MINUTES);
        let lived = if caught_up > 0 {
            years.min(caught_up)
        } else {
            years
        };
        skip.as_minutes_floor() > lived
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
    /// settles its timeline years (`we_sim::daily`: polity, cataclysms, population), and of their days only those
    /// that hold a birth, a law case, a hazard or a hurt body. It runs in one piece
    /// and refreshes the graphs only at its end. There the sites in focus settle the local
    /// hazards of the last days of these years and what is left of their last year as missed days
    /// (`retier`), and then a new generation of residents fills the places that the dead and those born since
    /// leave open (`next_generation`); a site out of focus stays Statistical.
    ///
    /// Whoever it takes off screen is at home from its start on, as the hazards of the skip take it (`send_home`): who dies in it
    /// is found there, wherever he stood when it began. At its end the living stand where the hour has them
    /// (`seat_by_schedule`).
    pub(crate) fn long_skip(&mut self, target: Instant) -> Result<(), EngineError> {
        let from = self.st.now;
        let far = self.is_far(target.since(from));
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
        // The homes of today: who lost his or moved since the last midnight goes to the new one.
        self.refresh_places();
        self.send_home(target);
        let day_of = |at: Instant| at.minute().0.div_euclid(STD_DAY_MINUTES);
        let began = day_of(from);
        let mut tended = began;
        if far {
            self.advance_world(target);
            if !self.ended {
                self.retier();
                self.next_generation();
            }
        } else {
            let before = self.links_day();
            let folded = we_sim::daily::fold_timed(&mut self.st, &self.or, target);
            self.log_sim_at(folded);
            if self.st.now > from {
                self.clock_moved(before);
            }
            while !self.ended && self.st.now < target {
                self.refresh_places();
                self.send_home(target);
                self.advance_world(target.min(next_on_grid(self.st.now, STD_DAY_MINUTES)));
                // People sow, reap and milk in a skip too: they eat of it before its end.
                let day = day_of(self.st.now);
                if !self.ended && day.div_euclid(TENDED_DAYS) > tended.div_euclid(TENDED_DAYS) {
                    self.acts_day(Instant::at_minute(day * STD_DAY_MINUTES), day, began);
                    tended = day;
                }
            }
        }
        // The day boundary of the acts store, as `grid_hooks` runs it at every midnight. Here it runs every
        // `TENDED_DAYS` and for the last midnight passed: the families catch up the days before it, so what is done
        // after the skip finds the plots, fires and traces of its own day. The acts in the log were done before the
        // skip, on the day it began.
        let day = day_of(self.st.now);
        if day > tended {
            self.acts_day(Instant::at_minute(day * STD_DAY_MINUTES), day, began);
        }
        if self.st.now > from {
            self.refresh_places();
            self.seat_by_schedule(from);
        }
        self.reassign_lod();
        self.refresh_places();
        self.bring_the_dead();
        Ok(())
    }

    /// Everybody whom a skip up to `target` takes off screen goes home: now, or when what he does ends. The register named
    /// the place where he stood when the skip began, and that is where the dead of the skip were laid down: a skip in two
    /// parts, which seats the living in between, laid them elsewhere than one in one piece. Who is not free to go stays where
    /// he is, as in `seat_by_schedule`; he goes on one of the next days, when he is free.
    fn send_home(&mut self, target: Instant) {
        let now = self.st.now;
        let mut going: Vec<(ActorId, PlaceId, Instant)> = Vec::new();
        for (pid, p) in self.st.people.iter() {
            let a = ActorId::Person(pid);
            let free = Instant::at_minute(p.plan.busy_until).max(now);
            if !p.core.alive
                || p.scene_held.is_some()
                || p.ext.squad.is_some()
                || p.on_road()
                || free >= target
                || we_sim::law::in_custody(&self.st, pid)
            {
                continue;
            }
            let Some(home) = self
                .graphs
                .get(&p.core.site)
                .and_then(|g| g.home_of.get(&pid))
                .copied()
            else {
                continue;
            };
            let row = self.st.whereabouts.where_is(a);
            if row.is_some_and(|w| w.transit.is_none() && w.place != home) {
                going.push((a, home, free));
            }
        }
        for (a, home, free) in going {
            self.st.whereabouts.relocate(a, home, None, free);
            self.st.end_contacts(a, free);
        }
    }

    /// Puts everybody whom a skip that began at `from` took off screen where his schedule has him now: at work inside
    /// a shift, else at home. No arrival is noted: the attendance of a shift that began in the skip is not judged.
    /// A soldier stays in the camp, a prisoner in custody, a traveller on his road, and whoever acts on past the end
    /// of the skip where he acts.
    pub(super) fn seat_by_schedule(&mut self, from: Instant) {
        let now = self.st.now;
        let mut seats: Vec<(PersonId, PlaceId, PlaceId)> = Vec::new();
        for (pid, p) in self.st.people.iter() {
            let a = ActorId::Person(pid);
            if p.ext.acts_from <= from {
                continue;
            }
            // Nobody without a row, and nobody on a way.
            if self
                .st
                .whereabouts
                .where_is(a)
                .is_none_or(|w| w.transit.is_some())
            {
                continue;
            }
            let Some(g) = self.graphs.get(&p.core.site) else {
                continue;
            };
            let Some(to) = we_sim::agents::by_schedule(&self.st, &self.or, pid, now)
                .filter(|to| g.place(*to).is_some())
            else {
                continue;
            };
            seats.push((pid, g.home_of.get(&pid).copied().unwrap_or(g.street), to));
        }
        for (pid, home, to) in seats {
            let a = ActorId::Person(pid);
            self.st.whereabouts.remove(a);
            // Without a time: he was at home all the hours before, as the hazards of the skip took it.
            if let Err(e) = self.st.whereabouts.place(a, home, None, None) {
                self.gap("world.skip.seat", format!("{pid:?}:{e}"));
            } else if to != home {
                self.st.whereabouts.relocate(a, to, None, now);
            }
        }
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

    /// Adds the settlements where remains lie at a place: they keep their places though nobody who is known lives there any more.
    fn sites_of_remains(&self, sites: &mut BTreeSet<SiteId>) {
        let items = &self.st.items;
        let laid: BTreeSet<PlaceId> = items
            .iter()
            .filter(|it| it.lump.as_ref().is_some_and(|l| l.was.is_some()))
            .filter_map(|it| match items.root(&it.at)? {
                we_contracts::items::ItemAt::Place { holder, .. } => Some(*holder),
                _ => None,
            })
            .collect();
        for place in laid {
            // The graphs in use only save the search: a place id belongs to one settlement.
            let known = self.graphs.iter().find(|(_, g)| g.place(place).is_some());
            let site = known
                .map(|(site, _)| *site)
                .or_else(|| we_sim::remains::place_kind(&self.st, place).map(|k| k.site));
            sites.extend(site);
        }
    }

    /// The houses that hold nothing and are nobody's home are forgotten. A lost home still counts: its people may go back.
    fn drop_empty_houses(&mut self) {
        if self.st.sites.values().all(|s| s.houses.is_empty()) {
            return;
        }
        let items = &self.st.items;
        let mut kept: BTreeSet<PlaceId> = items
            .iter()
            .filter_map(|it| match items.root(&it.at)? {
                we_contracts::items::ItemAt::Place { holder, .. } => Some(*holder),
                _ => None,
            })
            .collect();
        for p in self.st.people.values().filter(|p| p.core.alive) {
            let left = p.ext.left.as_ref();
            let lost = [
                p.ext.displaced.as_ref(),
                left.and_then(|l| l.displaced.as_ref()),
            ];
            kept.extend(p.ext.home);
            kept.extend(left.and_then(|l| l.home));
            kept.extend(lost.into_iter().flatten().filter_map(|d| d.home));
        }
        for (_, s) in self.st.sites.iter_mut() {
            s.houses.retain(|id, _| kept.contains(id));
        }
    }

    /// The place graphs of the sites with materialised people or with remains, as the state has them now.
    pub(super) fn graphs_of_state(&self) -> BTreeMap<SiteId, SiteGraph> {
        let mut sites: BTreeSet<SiteId> = BTreeSet::new();
        for (_, p) in self.st.people.iter() {
            if p.core.alive && !p.on_road() {
                sites.insert(p.core.site);
            }
        }
        self.sites_of_remains(&mut sites);
        let mut graphs = BTreeMap::new();
        for site in sites {
            // Open water at the site: stored with it, from the hydrology of the planet, because this runs at every
            // refresh and every snapshot.
            let water = self
                .st
                .sites
                .get(site)
                .is_some_and(|s| s.ground.contains(&we_society::geo::Ground::Water));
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
        let roads = Arc::new(roads);
        we_sim::homes::walks::take(&mut self.st, Arc::clone(&roads));
        self.or.roads = Some(roads);
        self.graphs = graphs;
    }

    /// After a test changed the place graphs: the roads and the light go by them too.
    #[cfg(test)]
    pub(crate) fn graphs_changed(&mut self) {
        self.use_graphs(self.graphs.clone());
    }

    /// Rebuilds the place graphs from the state, takes them into use and puts people without a
    /// place at their home, a soldier in the camp; who is on a journey has no place. Who has another home in the new graph is registered there and does not
    /// move (DECISIONS 65). This changes where people are, so it runs at fixed instants and inputs
    /// only, never at a load (`load_snapshot`).
    pub(crate) fn refresh_places(&mut self) {
        let graphs = self.graphs_of_state();
        let mut moves: Vec<(PersonId, PlaceId, Option<PlaceId>)> = Vec::new();
        for (pid, p) in self.st.people.iter() {
            if !p.core.alive || p.on_road() {
                continue;
            }
            let Some(g) = graphs.get(&p.core.site) else {
                continue;
            };
            let home = g.home_of.get(&pid).copied();
            let here = self.st.whereabouts.bound_for(ActorId::Person(pid));
            let known = here.is_some_and(|h| g.place(h).is_some());
            if !known || p.ext.home != home {
                let at = if p.ext.squad.is_some() {
                    we_sim::polity::muster_place(Some(&g.graph))
                } else {
                    home
                };
                moves.push((pid, at.unwrap_or(g.street), home));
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
            let Some((label, address)) = self
                .st
                .people
                .get(pid)
                .map(|p| (we_sim::hazards::dwelling_key(p), p.ext.address))
            else {
                continue;
            };
            let left = self.st.people.get(pid).and_then(|p| p.ext.home);
            // Another home in the new graph is no movement, so this comes before `put`.
            we_sim::hazards::register_home(
                &mut self.st,
                pid,
                registered,
                home,
                |h| g.place(h).is_some(),
                label,
                address,
            );
            let lives = self.st.people.get(pid).and_then(|p| p.ext.home);
            if let (Some(from), Some(to)) = (left, lives) {
                let (site, now) = (g.graph.settlement, self.st.now);
                we_sim::home_goods::move_house(&mut self.st, site, from, to, now);
            }
            let here = self.st.whereabouts.bound_for(ActorId::Person(pid));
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
        let come: Vec<SiteId> = graphs
            .keys()
            .filter(|site| !self.graphs.contains_key(*site))
            .copied()
            .collect();
        self.use_graphs(graphs);
        self.drop_empty_houses();
        // The country first: the houses, their things and the wood of their season come out of it.
        self.lay_out_ground(&come);
        let now = self.st.now;
        we_sim::home_goods::furnish_new(&mut self.st, &self.or, now);
        // What lies in the open country of a settlement that comes into focus is as old as it is now.
        for site in come {
            self.bring_strays(site, self.st.now);
        }
    }

    /// Where a person is at the world clock; None on the way from one place to another, and for who has no place.
    pub(crate) fn here_now(&self, pid: PersonId) -> Option<PlaceId> {
        we_sim::agents::where_at(&self.st, pid, self.st.now)
    }

    /// The persons who are at a place at the world clock, in id order.
    pub(crate) fn who_is_at(&self, place: PlaceId) -> Vec<PersonId> {
        we_sim::agents::people_at(&self.st, place, self.st.now)
    }

    /// The place of a person now and the graph it belongs to. Who is on the way between two places is on the
    /// stretch of street he has come to; who is on a journey is in no settlement (None).
    pub(crate) fn place_of(&self, pid: PersonId) -> Option<(&SiteGraph, PlaceId)> {
        let p = self.st.people.get(pid).filter(|p| !p.on_road())?;
        let g = self.graphs.get(&p.core.site)?;
        let here = self
            .here_now(pid)
            .filter(|h| g.place(*h).is_some())
            .unwrap_or(g.street);
        Some((g, here))
    }

    // ---- tiers --------------------------------------------------------------------------------

    /// The focus set (ARCHITECTURE.md 7.3): sites of controlled persons and the watch points. Nobody watches the
    /// town a traveller left; the next one comes into focus when he is there.
    pub(crate) fn focus(&self) -> BTreeSet<SiteId> {
        let mut f = self.watch.clone();
        for s in self.sessions.values() {
            if let Some(p) = self.st.people.get(s.person) {
                if p.core.alive && !p.on_road() {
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
    /// (`we_sim::daily::hazards_to_cursor`) and the days since the last of them, is settled at once, by the people
    /// who lived it: whoever is materialised after this did not. The rows of those days stand in the log before the
    /// new tier of the site, and the hazards of the day that is open there are drawn before anybody acts in it.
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
        // The tier changes first, because `settle_missed` settles only sites that are not Statistical; it is told
        // after the rows of the missed days, which are older.
        let mut untold = Vec::new();
        for (site, lod) in plan {
            if back.contains(&site) {
                untold.extend(self.change_lod(site, lod).map(|rows| (site, lod, rows)));
            } else {
                self.set_lod(site, lod);
            }
        }
        if !back.is_empty() {
            self.refresh_places();
            let before = self.links_day();
            let mut past = Vec::new();
            for site in &back {
                past.extend(we_sim::daily::hazards_to_cursor(
                    &mut self.st,
                    &self.or,
                    *site,
                ));
            }
            past.extend(we_sim::daily::settle_missed(&mut self.st, &self.or));
            for site in &back {
                let now = self.st.now;
                let kept = we_sim::home_goods::come_back(&mut self.st, &self.or, *site, now);
                past.extend(kept.into_iter().map(|e| (now, e)));
            }
            past.sort_by_key(|(t, _)| *t);
            self.log_sim_at(past);
            for (site, lod, rows) in untold {
                self.tell_lod(site, lod, rows);
            }
            self.clock_moved(before);
            for site in &back {
                let learnt = we_sim::daily::own_life_on_return(&mut self.st, *site);
                self.log_sim(learnt);
            }
            let open = we_sim::hazards::draw_open_days(&mut self.st, &self.or);
            self.log_sim_at(open);
        }
    }

    /// \[NEW\] (goldens:G6, DECISIONS 60) The return from a far skip: a new generation of residents fills every
    /// settlement that has a roster, around those who still live there. The deaths, births and marriages of the skip
    /// must be settled: the roster counts who lives there, so it fills only what the descendants leave open. The
    /// tier, the townspeople, the species and the reasons of the settlement are those of the year of the return.
    pub(super) fn next_generation(&mut self) {
        let (now, year) = (self.st.now, self.st.now.year());
        for site in self.rosters.keys().copied().collect::<Vec<_>>() {
            let gap = we_sim::polity::refresh_place(&mut self.st, &self.or, site, year);
            self.log_sim(gap.into_iter().collect());
            let Some(prev) = self.rosters.get(&site) else {
                continue;
            };
            let Some(epoch) = genesis::next_epoch(
                &prev.epoch,
                &self.spec,
                &self.cfg,
                &self.derived,
                &self.st,
                now,
                &self.or,
            ) else {
                continue;
            };
            if let Some(about) = genesis::short_of(&self.spec, &epoch) {
                self.gap("world.genesis.persons", about);
            }
            let generation = epoch.generation;
            let planned = genesis::Roster::plan(self.seed, epoch, &|s| {
                we_sim::life::kind_or_human(&self.or, s)
            });
            self.take_generation(site, generation, planned);
        }
    }

    /// Takes a planned generation into use. One that cannot be planned is a gap in the log: the roster
    /// stays that of the generation before, of which only those are still materialised whose life span has
    /// not ended, so nobody dead comes back and the settlement may stay empty.
    pub(super) fn take_generation(
        &mut self,
        site: SiteId,
        generation: u32,
        planned: Result<genesis::Roster, GenesisError>,
    ) {
        match planned {
            Ok(roster) => {
                self.rosters.insert(site, roster);
            }
            Err(e) => self.gap(
                "world.residents.generation",
                format!("{site:?}, generation {generation}: {e}"),
            ),
        }
    }

    /// Materialises the roster households near the observed agents (owner decision 10, w1 8.5): in a watched
    /// settlement the household at position 0 (that of genesis, or the known people who live there), around a
    /// controlled resident his own; every household within `genesis::RESIDENT_WINDOW` roster positions of one of
    /// them is added. A settlement that is observed for the first time gets its roster here. Materialised residents
    /// stay (they only become unobserved).
    pub(crate) fn materialise_near_observed(&mut self) {
        let now = self.st.now;
        let mut anchors: BTreeMap<SiteId, BTreeSet<u32>> = BTreeMap::new();
        for site in &self.watch {
            anchors.entry(*site).or_default().insert(0);
        }
        let mut played: Vec<(SiteId, String)> = Vec::new();
        for s in self.sessions.values() {
            if let Some(p) = self
                .st
                .people
                .get(s.person)
                .filter(|p| p.core.alive && !p.on_road())
            {
                played.push((p.core.site, p.core.natural.clone()));
                anchors.entry(p.core.site).or_default();
            }
        }
        for site in anchors.keys() {
            if self.rosters.contains_key(site) || !self.st.sites.contains(*site) {
                continue;
            }
            let base = u32::try_from(self.st.residents(*site).len()).unwrap_or(u32::MAX);
            let Some(epoch) = genesis::epoch_at(
                &self.spec,
                &self.cfg,
                &self.derived,
                &self.st,
                *site,
                0,
                now,
                base,
                &self.or,
            ) else {
                continue;
            };
            let planned = genesis::Roster::plan(self.seed, epoch, &|s| {
                we_sim::life::kind_or_human(&self.or, s)
            });
            self.take_generation(*site, 0, planned);
        }
        let mut events = Vec::new();
        let mut new = BTreeSet::new();
        for (site, mut at) in anchors {
            // Materialising changes the state and never the rosters.
            let Some(roster) = self.rosters.get(&site) else {
                continue;
            };
            at.extend(
                played
                    .iter()
                    .filter(|(s, _)| *s == site)
                    .map(|(_, natural)| roster.position(natural)),
            );
            for i in roster.near(&at, genesis::RESIDENT_WINDOW) {
                match genesis::materialise_household(
                    &mut self.st,
                    &self.or,
                    roster,
                    i,
                    now,
                    &mut events,
                ) {
                    Ok(ids) => new.extend(ids),
                    Err(e) => {
                        if let Some(g) = self.st.gap(
                            "world.residents.materialise",
                            format!("{site:?}, household {i}:{e}"),
                        ) {
                            events.push(g);
                        }
                    }
                }
            }
        }
        if !new.is_empty() {
            genesis::settle_new(&mut self.st, &self.or, &self.derived, &new, &mut events);
        }
        self.log_sim(events);
    }

    /// Changes the tier of a site and tells it.
    pub(crate) fn set_lod(&mut self, site: SiteId, lod: Lod) {
        if let Some(rows) = self.change_lod(site, lod) {
            self.tell_lod(site, lod, rows);
        }
    }

    /// Changes the tier; the rows are for `tell_lod`. None = refused, and the gap is logged.
    fn change_lod(&mut self, site: SiteId, lod: Lod) -> Option<Vec<SimEvent>> {
        match self.st.set_site_lod(site, lod) {
            Ok(ev) => Some(ev),
            Err(e) => {
                self.gap("world.lod", format!("{site:?}:{e}"));
                None
            }
        }
    }

    /// Logs a changed tier.
    fn tell_lod(&mut self, site: SiteId, lod: Lod, rows: Vec<SimEvent>) {
        self.log_sim(rows);
        self.emit(WorldEvent::SiteLod { site, lod });
    }
}

/// The first instant after `now` on the grid of every `grid` standard minutes.
pub(super) fn next_on_grid(now: Instant, grid: i64) -> Instant {
    let m = now.minute().0;
    Instant::at_minute(m.div_euclid(grid).saturating_add(1).saturating_mul(grid))
}

/// Moves an actor to a place at once, now (the registry's `place` is for first placement only). Whoever goes away lets
/// go of whom he held and no longer hides.
pub(crate) fn put(st: &mut WorldState, a: ActorId, to: PlaceId) -> bool {
    let left = st.whereabouts.bound_for(a) != Some(to);
    st.whereabouts.relocate(a, to, None, st.now);
    if left {
        let now = st.now;
        st.end_contacts(a, now);
    }
    st.whereabouts.bound_for(a) == Some(to)
}

/// Has an actor at a place now, as a deed of the world: the arrival counts for his work. Who is there already keeps
/// his position and his trail.
pub(crate) fn place_now(st: &mut WorldState, a: ActorId, to: PlaceId) {
    let now = st.now;
    if st.whereabouts.bound_for(a) == Some(to) && st.whereabouts.place_at(a, now) == Some(to) {
        return;
    }
    put(st, a, to);
    if let Some(pid) = a.person() {
        we_sim::effects::note_arrival(st, pid, to, now);
    }
}
