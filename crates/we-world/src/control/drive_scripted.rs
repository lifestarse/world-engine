use super::*;

impl<S: EventStore> Engine<S> {
    /// Asks each scripted controller at a decision point once, in id order. The world settles
    /// after every decision, before the next controller looks: replay settles after each logged
    /// decision too, so both see the same world.
    pub(in super::super) fn drive_scripted(&mut self) -> Result<bool, EngineError> {
        if self.replaying {
            return Ok(false);
        }
        let due: Vec<ControllerId> = self
            .sessions
            .values()
            .filter(|s| {
                s.scripted && self.scripted.contains_key(&s.controller) && self.needs_decision(s)
            })
            .map(|s| s.controller)
            .collect();
        let mut progress = false;
        for c in due {
            // The decision of an earlier controller may have changed this one's situation.
            if !self
                .sessions
                .get(&c)
                .is_some_and(|s| self.needs_decision(s))
            {
                continue;
            }
            let Ok((obs, changed)) = self.observe_session(c, true) else {
                continue;
            };
            let Some(mut ctl) = self.scripted.remove(&c) else {
                continue;
            };
            let decision = ctl.decide(&obs);
            self.scripted.insert(c, ctl);
            // The `IntentSubmitted` row replays the observation by itself, but not that it was shown to
            // the controller; the others replay neither.
            let shown = self
                .sessions
                .get(&c)
                .is_some_and(|s| !nothing_shown(&s.shown));
            if changed && (shown || !matches!(decision, Decision::Act(_))) {
                self.emit(WorldEvent::Observed { controller: c });
            }
            match decision {
                Decision::Act(intent) => {
                    let _ = self.submit_with(c, intent, &obs);
                }
                Decision::Defer => self.defer_inner(c),
                Decision::Wait(span) => self.wait_inner(c, span),
            }
            self.settle_world()?;
            progress = true;
        }
        Ok(progress)
    }

    /// The observation of a controller at the current instant (ARCHITECTURE.md 9.4). Outside a
    /// decision point the observation is built on a copy of the session, so that looking never
    /// changes the world's fingerprint; at a decision point a change of the session (new handles,
    /// a new menu) is logged as `Observed`.
    pub fn observe(&mut self, c: ControllerId) -> Result<Observation, ControlError> {
        let (obs, changed) = self.observe_session(c, true)?;
        if changed {
            self.emit(WorldEvent::Observed { controller: c });
        }
        Ok(obs)
    }

    /// Builds the observation; at a decision point the session keeps its handles and menu. The
    /// flag says whether that changed the session: the caller logs it. `shown`: the controller gets to
    /// see it; the observation his answer is checked against is not shown to him.
    pub(crate) fn observe_session(
        &mut self,
        c: ControllerId,
        shown: bool,
    ) -> Result<(Observation, bool), ControlError> {
        let mut s = self
            .sessions
            .get(&c)
            .cloned()
            .ok_or(ControlError::NotAttached(c))?;
        if s.died || !self.st.people.get(s.person).is_some_and(|p| p.core.alive) {
            return Err(ControlError::Died(c));
        }
        let at_point = self.needs_decision(&s);
        let obs = self.build_observation(&mut s)?;
        if shown {
            s.shown = [
                s.inbox.heard.len(),
                s.inbox.felt.len(),
                s.inbox.results.len(),
            ];
        }
        let changed = at_point && self.sessions.get(&c) != Some(&s);
        if changed {
            self.sessions.insert(c, s);
        }
        Ok((obs, changed))
    }

    /// Submits the decision of an external controller. Returns what the normalizer changed
    /// (w3 3.9); an intent outside a decision point is `Stale` and not applied. Refused while
    /// the engine is degraded; when the journal commit after the intent fails the intent is
    /// applied in memory but not durable: `ControlError::Commit`, and the engine is degraded.
    pub fn submit(
        &mut self,
        c: ControllerId,
        intent: Intent,
    ) -> Result<Vec<IntentIssue>, ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        let s = self.sessions.get(&c).ok_or(ControlError::NotAttached(c))?;
        if s.died {
            return Err(ControlError::Died(c));
        }
        if !self.needs_decision(s) {
            return Ok(vec![IntentIssue::Stale]);
        }
        // The `IntentSubmitted` row replays this observation.
        let (obs, _) = self.observe_session(c, false)?;
        let issues = self.submit_with(c, intent, &obs)?;
        self.settle().map_err(ControlError::Engine)?;
        self.commit_input().map_err(ControlError::Commit)?;
        Ok(issues)
    }

    pub(in super::super) fn submit_with(
        &mut self,
        c: ControllerId,
        intent: Intent,
        obs: &Observation,
    ) -> Result<Vec<IntentIssue>, ControlError> {
        let person = self
            .sessions
            .get(&c)
            .map(|s| s.person)
            .ok_or(ControlError::NotAttached(c))?;
        let mut issues = check_intent(&intent, obs);
        let (normalized, changed) = normalize_intent(&intent, obs);
        for i in changed {
            if !issues.contains(&i) {
                issues.push(i);
            }
        }
        let tick = obs.tick.n;
        self.emit(WorldEvent::IntentSubmitted {
            controller: c,
            person,
            tick,
            intent,
            normalized: normalized.clone(),
            issues: issues.clone(),
        });
        self.apply_intent(c, &normalized, &issues);
        Ok(issues)
    }

    /// One-off deferral: the NPC policy drives the person for a standard hour (\[NEW\]) or, in a
    /// scene, for this moment.
    pub fn defer(&mut self, c: ControllerId) -> Result<(), ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        if !self.sessions.contains_key(&c) {
            return Err(ControlError::NotAttached(c));
        }
        self.defer_inner(c);
        self.settle().map(|_| ()).map_err(ControlError::Engine)
    }

    pub(crate) fn defer_inner(&mut self, c: ControllerId) {
        self.note_unknown_light(c);
        let now = self.st.now;
        let Some(s) = self.sessions.get_mut(&c) else {
            return;
        };
        let person = s.person;
        s.tick += 1;
        s.decided();
        s.autopilot = true;
        let in_scene = self
            .st
            .people
            .get(person)
            .and_then(|p| p.scene_held)
            .and_then(|id| self.scenes.get(&id))
            .map(|run| run.time_of(run.scene.moment + 1));
        s.defer_until = Some(in_scene.unwrap_or(now.saturating_add(Span::hours(1))));
        let _ = self.st.set_control(person, ControlKind::Npc);
        self.emit(WorldEvent::Deferred {
            controller: c,
            person,
        });
    }

    /// The person waits for `span` (at least a minute) or, in a scene, for this moment.
    pub fn wait(&mut self, c: ControllerId, span: Span) -> Result<(), ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        if !self.sessions.contains_key(&c) {
            return Err(ControlError::NotAttached(c));
        }
        self.wait_inner(c, span);
        self.settle().map(|_| ()).map_err(ControlError::Engine)
    }

    pub(crate) fn wait_inner(&mut self, c: ControllerId, span: Span) {
        self.note_unknown_light(c);
        let Some(s) = self.sessions.get_mut(&c) else {
            return;
        };
        let person = s.person;
        s.tick += 1;
        s.decided();
        let minutes = span.as_minutes_ceil().max(1);
        self.emit(WorldEvent::Waited {
            controller: c,
            person,
            minutes,
        });
        if self
            .st
            .people
            .get(person)
            .is_some_and(|p| p.scene_held.is_some())
        {
            if let Some(s) = self.sessions.get_mut(&c) {
                s.pending = Some(Pending {
                    kind: MenuKind::Wait,
                    say: None,
                    to: None,
                });
            }
        } else {
            self.busy(person, minutes);
        }
    }

    /// Switches the autopilot of a session: while on, the NPC policy decides for the person.
    pub fn set_autopilot(&mut self, c: ControllerId, on: bool) -> Result<(), ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        let s = self
            .sessions
            .get_mut(&c)
            .ok_or(ControlError::NotAttached(c))?;
        let person = s.person;
        s.decided();
        s.autopilot = on;
        s.defer_until = None;
        let _ = self.st.set_control(
            person,
            if on {
                ControlKind::Npc
            } else {
                ControlKind::External(c)
            },
        );
        self.emit(WorldEvent::Autopilot { controller: c, on });
        if !on {
            // As in `attach`: he may be asked at once.
            self.bodies_to_clock();
        }
        Ok(())
    }

    /// Marks a person busy for `minutes` from now.
    pub(crate) fn busy(&mut self, pid: PersonId, minutes: i64) {
        let until = self.st.now.minute().0.saturating_add(minutes.max(1));
        let old = self.st.people.get(pid).map(|p| p.plan.busy_until);
        if let Some(p) = self.st.people.get_mut(pid) {
            p.plan.busy_until = until;
        }
        self.st.schedule_wake(pid, old);
    }
}
