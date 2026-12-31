//! Runs due moments of open scenes, names who woke, closes or fails scenes, releases who leaves, and builds the scene log and fingerprint.

use super::*;

impl<S: EventStore> Engine<S> {
    /// Closes a scene (w3 3.18): link end point, fold-back, release of the cast.
    ///
    /// A failing `scene_end` (w2 3.1: every link still ran it, the first error is returned)
    /// fails the scene: `SceneFailed`, end [`SCENE_FAILED`] without a fight reason, and no
    /// pursuit scene follows. The fold-back effects are still applied: they are what the links
    /// that ended cleanly (and the moments before) handed back, and links write part of their
    /// fold-back straight into the world, so dropping the queued rest would leave the world half
    /// folded. The cast is released either way, and who is in panic then, from the scene or from the
    /// daily pass, drops the old plan (`act_on_fear`). Who got out by an exit is behind it already
    /// (`go_from`); the others stay where they stand. Whom nobody plays goes on from there (`go_on`).
    pub(crate) fn close_scene(
        &mut self,
        id: SceneId,
        end: &str,
        fight_reason: Option<FightEndReason>,
    ) -> Result<(), EngineError> {
        let Some(mut run) = self.scenes.remove(&id) else {
            return Ok(());
        };
        let at = run.next_time().max(self.st.now);
        let pursuit = if fight_reason == Some(FightEndReason::Fled) {
            self.pursuit_of(&run, at)
        } else {
            None
        };
        let gone = self.escaped(&run);
        let stood: Vec<(ActorId, we_core::geo::Xy)> = run
            .scene
            .actors
            .iter()
            .filter(|(a, _)| !gone.contains_key(a))
            .filter_map(|(a, x)| Some((*a, x.pos?)))
            .collect();
        let log = scene_log(&run, end, fight_reason)?;
        // The wood of a moment that failed is in the fire before the links tell what was used up.
        self.settle_scene_fires(&mut run.scene, at);
        let ended = {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            self.links.scene_end(&mut run.scene, &mut w, log.as_ref())
        };
        self.log_link_gaps(&run.scene, &mut run.diag_logged);
        self.keep_attacks(&mut run.scene);
        let (end, fight_reason, pursuit) = match ended {
            Ok(()) => (end, fight_reason, pursuit),
            Err(e) => {
                self.note_failure(id, &e);
                (SCENE_FAILED, None, None)
            }
        };
        self.settle_scene_fires(&mut run.scene, at);
        let fx = std::mem::take(&mut run.scene.effects);
        self.apply_link_effects(&fx, at);
        self.fold_gear(&run.scene, None, at);
        self.settle_minds(&mut run, None, at);
        let cast: Vec<ActorId> = self
            .st
            .scenes
            .get(id)
            .map(|s| s.cast.clone())
            .unwrap_or_default();
        let mut cast_persons: BTreeSet<PersonId> =
            run.scene.actors.keys().filter_map(|a| a.person()).collect();
        // A long act goes on after the scene (`daily_acts`); who got away has left it.
        self.with_open_gear(|e| {
            for a in gone.keys() {
                e.interrupt_acts_of(*a, Some(&run), at);
            }
        });
        run.busy.clear();
        cast_persons.extend(cast.iter().filter_map(|a| a.person()));
        let mut released: Vec<PersonId> = Vec::new();
        for a in cast {
            let Some(pid) = a.person() else { continue };
            if self
                .st
                .people
                .get(pid)
                .is_some_and(|p| p.scene_held == Some(id))
            {
                self.release(a, gone.get(&a).copied(), at);
                released.push(pid);
            }
        }
        // The things of the dead lie where the scene left them, and it holds nobody any more: the estate
        // takes what is still on him.
        for pid in &cast_persons {
            if !self.person_lives(*pid) {
                let evs = we_sim::estate::hand_over(&mut self.st, &self.or, *pid, at);
                self.log_sim(evs);
                self.lay_down(*pid, &stood, at);
            }
        }
        self.act_on_fear(&mut run.scene, released, at);
        for (a, p) in stood {
            let here = a.person().and_then(|pid| self.here_now(pid));
            if here == Some(run.spec.place) {
                self.st.whereabouts.set_pos(a, Some(p));
            }
        }
        self.settle_beasts(&run, &BTreeMap::new(), |_| None, at, true);
        self.st.scenes.remove(id);
        // Only the decisions of this scene's cast are void; controllers in other open scenes
        // keep the decision they already gave.
        for s in self.sessions.values_mut() {
            if cast_persons.contains(&s.person) {
                s.pending = None;
            }
        }
        let fingerprint = moment_print(&run.scene)?;
        self.emit(WorldEvent::SceneClosed {
            scene: id,
            end: end.to_string(),
            fight_reason,
            moments: run.scene.moment,
            fingerprint,
        });
        if let Some(p) = pursuit {
            self.open_pursuit(p);
        }
        self.go_on(&run, at);
        Ok(())
    }

    /// \[NEW\] Where somebody goes who got away: home, or from there out of the way (`SiteGraph::way_off`). `from`: what he
    /// ran from; `here`: where he is.
    pub(super) fn refuge(&self, pid: PersonId, from: PlaceId, here: PlaceId) -> Option<PlaceId> {
        let g = self.graphs.get(&self.st.people.get(pid)?.core.site)?;
        let home = g.home_of.get(&pid).copied();
        home.filter(|h| *h != from && *h != here)
            .or_else(|| g.way_off(here))
    }

    /// \[NEW\] After a scene nobody stands where it left him: who got away goes home, and whom it took in on his way goes on
    /// with it. Who is played decides for himself, and so does the pursuit for those it holds.
    fn go_on(&mut self, run: &SceneRun, at: Instant) {
        let here = run.spec.place;
        let mut ways: BTreeMap<PersonId, (PlaceId, Option<PlaceId>)> = BTreeMap::new();
        for (a, to) in &run.bound {
            if let Some(pid) = a.person() {
                ways.insert(pid, (here, Some(*to)));
            }
        }
        if !run.scene.indoors {
            for pid in run.scene.actors.keys().filter_map(|a| a.person()) {
                let fled = run.scene.fight.as_ref().is_some_and(|f| {
                    f.has_status(
                        ActorId::Person(pid),
                        we_contracts::scales::FightStatus::Fled,
                    )
                });
                if fled {
                    ways.insert(pid, (here, self.refuge(pid, here, here)));
                }
            }
        }
        for (a, w) in &run.away {
            if let Some(pid) = a.person() {
                ways.insert(pid, (w.place, self.refuge(pid, here, w.place)));
            }
        }
        for (pid, (from, to)) in ways {
            let a = ActorId::Person(pid);
            let up = self.st.people.get(pid).is_some_and(|p| {
                let b = p.body.as_ref();
                p.core.alive
                    && p.scene_held.is_none()
                    && b.is_some_and(|b| b.vit.conscious() && !b.asleep())
            });
            let there = self.st.whereabouts.place_at(a, self.st.now) == Some(from);
            let kept = we_sim::law::in_custody(&self.st, pid)
                || we_sim::marks::held_fast(&self.st, pid, self.st.now).is_some();
            if let Some(to) = to.filter(|to| up && there && !kept && *to != from) {
                if !self.driven(pid) {
                    // Without a way he stays; `set_out` has written the gap.
                    let _ = self.set_out(pid, to, at);
                }
            }
        }
    }

    /// Lays down as matter the body of somebody who died in the scene, where the scene left him; `stood`: the
    /// points of those who did not get off the arena.
    fn lay_down(&mut self, pid: PersonId, stood: &[(ActorId, we_core::geo::Xy)], at: Instant) {
        let bodily = self.st.people.get(pid).is_some_and(|p| p.body.is_some());
        let item = we_sim::remains::lay(&mut self.st, pid, at);
        let point = stood
            .iter()
            .find(|(a, _)| *a == ActorId::Person(pid))
            .map(|(_, p)| *p);
        if let (Some(p), Some(it)) = (point, item.and_then(|i| self.st.items.get_mut(i))) {
            if let ItemAt::Place { pos, .. } = &mut it.at {
                *pos = Some(p);
            }
        }
        // Whose body was laid down before, or never known, tells nothing new.
        if bodily {
            self.log_sim(vec![we_sim::SimEvent::Remains {
                who: Some(pid),
                species: None,
                item,
                at,
            }]);
        }
    }

    /// Runs every scene moment that is due and decided. Returns whether anything happened.
    pub(crate) fn run_scenes(&mut self) -> Result<bool, EngineError> {
        let mut progress = false;
        let ids: Vec<SceneId> = self.scenes.keys().copied().collect();
        for id in ids {
            // Bounded: a scene cannot resolve more moments than its cap in one pass.
            for _ in 0..=u32::from(u16::MAX) {
                let now = self.st.now;
                // Before the inputs of a due moment: the hazards that struck since the last one, the
                // environment of its minute, the speeds of the cast in it, the doors and the world
                // arrivals at the door (w3 3.6.1, 3.14).
                if let Some(mut r) = self.scenes.remove(&id) {
                    let due = !r.ready && r.next_time() <= now;
                    if due {
                        let (site, water, at) = (r.site, r.water, r.next_time());
                        we_links::hazards::refresh(&mut r.scene, &self.st, &self.or, at.min(now));
                        we_links::fire::refresh(&mut r.scene, &self.st);
                        we_links::fire::acts::refresh_rooms(&mut r.scene, &self.st, at.min(now));
                        let mut c = std::mem::take(&mut r.envc);
                        self.refresh_env(&mut r.scene, site, water, &mut c, at);
                        r.envc = c;
                        self.cast_to_moment(&mut r, at);
                        self.load_speeds(&mut r.scene, site, at);
                        self.room_to_world(&mut r.scene, site);
                    }
                    self.scenes.insert(id, r);
                    if due {
                        self.arrivals(id);
                        self.passers_by(id);
                        self.guard_comes(id);
                        self.beasts_come(id);
                    }
                }
                let Some(run) = self.scenes.get_mut(&id) else {
                    break;
                };
                if run.next_time() > now {
                    break;
                }
                let mut made_ready = None;
                if !run.ready {
                    let reg = self.links;
                    let at = run.next_time();
                    let logged = run.scene.events.len();
                    let mut percepts = BTreeMap::new();
                    let actors = run.scene.actors.iter();
                    run.lived.stood = actors.filter_map(|(a, x)| Some((*a, x.pos?))).collect();
                    // The perceive point runs only after a clean before_inputs (w2 3.1).
                    let r = reg
                        .before_inputs(&mut run.scene)
                        .and_then(|()| reg.perceive(&mut run.scene, &mut percepts));
                    run.percepts = percepts;
                    run.ready = true;
                    made_ready = Some(run.scene.moment);
                    progress = true;
                    let new_events = run.scene.events.get(logged..).unwrap_or_default();
                    let woken = woken(new_events, |a| waking_cause(run.percepts.get(&a)));
                    if let Err(e) = r {
                        // The moment never reaches its inputs: the scene fails (w2 3.1).
                        self.fail_scene(id, &e)?;
                        break;
                    }
                    // Who woke decides in this moment, so his body is awake before he does.
                    self.wake_before_inputs(id, &woken, at);
                    self.hear_on_waking(id, &woken);
                }
                if !self.scene_decided(id) {
                    // The moment waits: its ready pass has no other row, and replay must run it
                    // before the inputs that follow.
                    if let Some(i) = made_ready {
                        self.emit(WorldEvent::MomentReady { scene: id, i });
                    }
                    break;
                }
                self.bystanders(id);
                self.resolve_moment(id)?;
                progress = true;
            }
        }
        Ok(progress)
    }

    /// External controllers of the cast that still owe a decision for the current moment.
    pub(crate) fn scene_decided(&self, id: SceneId) -> bool {
        let Some(run) = self.scenes.get(&id) else {
            return true;
        };
        self.sessions.values().all(|s| {
            let in_scene = self
                .st
                .people
                .get(s.person)
                .is_some_and(|p| p.scene_held == Some(id));
            let able = run
                .scene
                .actors
                .get(&ActorId::Person(s.person))
                .is_some_and(|a| a.able());
            !in_scene || !able || s.by_npc() || s.died || s.pending.is_some()
        })
    }

    /// Gives a person back to the world layer at `to` (or where they were). The holds of the scene and the
    /// work he attended end with it, and the hazards of the time it held him that it did not settle strike him.
    pub(super) fn release(&mut self, a: ActorId, to: Option<PlaceId>, at: Instant) {
        let Some(pid) = a.person() else { return };
        if let Some(to) = to {
            crate::engine::place_now(&mut self.st, a, to);
        }
        self.st.end_contacts(a, at);
        self.st.marks.forced.remove(&a);
        let left = self.act_left_min(pid);
        if left.is_none() {
            self.acts_ext.router.cancel(a);
        }
        let old = self.st.people.get(pid).map(|p| p.plan.busy_until);
        let mut since = None;
        if let Some(p) = self.st.people.get_mut(pid) {
            p.scene_held = None;
            since = p.held_since.take();
            let until = at.minute().0.saturating_add(left.unwrap_or(0));
            p.plan.busy_until = p.plan.busy_until.max(until);
        }
        self.st.schedule_wake(pid, old);
        if let Some(since) = since {
            let now = self.st.now;
            let rows = we_sim::hazards::settle_held(&mut self.st, &self.or, pid, since, now);
            self.log_sim_at(rows);
        }
    }

    /// Takes a person out of a scene that goes on (w3 3.14). The link folds back what the hazards of
    /// the scene left on them now: the fear, while the scene still knows their state (at the end of
    /// the scene it would have calmed), and the events already settled for them, which a midnight
    /// before the end of the scene must not settle again. Their captivity goes to the world with them
    /// (`society::leave`), what he heard, saw and was told too (`knowledge::leave`), and his things with their
    /// records (`fold_gear`): what he dropped stays, what he took goes with him. The fight of the scene has to know before (`fight::leave`), of everybody who
    /// leaves in the moment at once. The world acts for them from here on: to `to` he sets out on the road, whose
    /// way the caller has asked at the same instant.
    pub(super) fn leave_scene(
        &mut self,
        s: &mut Scene,
        a: ActorId,
        to: Option<PlaceId>,
        at: Instant,
    ) {
        let told = {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            let told = we_links::knowledge::leave(s, &mut w, a, at);
            we_links::hazards::leave(s, &mut w, a);
            told
        };
        if let Err(e) = told {
            self.gap("world.scene.knowledge", format!("{a:?}: {e}"));
        }
        self.fold_gear(s, Some(a), at);
        we_links::society::leave(s, &mut self.st, a);
        s.actors.remove(&a);
        self.release(a, None, at);
        if let (Some(pid), Some(to)) = (a.person(), to) {
            // Without a way he stays; `set_out` has written the gap.
            let _ = self.set_out(pid, to, at);
        }
        self.act_on_fear(s, a.person(), at);
    }

    /// What the scene leaves in the minds of `who` (None = of everybody): the fight deeds felt, once per
    /// doer at their strongest, and one talk for each pair that heard each other in words. Who hurt or
    /// threatened whom in this scene had no friendly talk with him. The rest stays for the end.
    pub(super) fn settle_minds(&mut self, run: &mut SceneRun, who: Option<ActorId>, at: Instant) {
        let now = at.minute().0;
        let hostile: BTreeSet<(ActorId, ActorId)> = run
            .felt
            .iter()
            .filter(|(_, f)| matches!(f.emotion.as_str(), "fear" | "anger"))
            .map(|(k, _)| *k)
            .collect();
        let mine = |k: &(ActorId, ActorId)| who.is_none_or(|w| k.0 == w || k.1 == w);
        let mut pairs = Vec::new();
        for ((a, b), m) in run.words.iter().filter(|(k, _)| k.0 < k.1 && mine(k)) {
            let Some(back) = run.words.get(&(*b, *a)) else {
                continue;
            };
            if hostile.contains(&(*a, *b)) || hostile.contains(&(*b, *a)) {
                continue;
            }
            if let (Some(x), Some(y)) = (a.person(), b.person()) {
                pairs.push((x, y, *m.max(back)));
            }
        }
        run.words.retain(|k, _| !mine(k));
        let evs = we_sim::contacts::conversed(&mut self.st, &self.or, &pairs, now);
        self.log_sim(evs);
        let (go, stay): (BTreeMap<_, _>, BTreeMap<_, _>) = std::mem::take(&mut run.felt)
            .into_iter()
            .partition(|(k, _)| who.is_none_or(|w| k.0 == w));
        run.felt = stay;
        for ((a, by), f) in go {
            let Some(pid) = a.person() else { continue };
            match we_mind::mind::mood::Emotion::from_key(&f.emotion) {
                Ok(e) => {
                    let doer = by.person().filter(|_| f.known);
                    let evs = we_sim::effects::feel_event(
                        &mut self.st,
                        &self.or,
                        pid,
                        &f.code,
                        doer,
                        e,
                        f.strength,
                        now,
                    );
                    self.log_sim(evs);
                }
                Err(e) => self.gap("world.scene.felt", format!("{}:{e}", f.emotion)),
            }
        }
    }

    /// \[NEW\] (spec-mind-perc:F4) Logs the fear the hazards link stored since the last call, and
    /// breaks off the action the `released` had before the scene if their fear calls for flight, as
    /// the daily pass does: a panic calms below the flee threshold within minutes, so a plan that
    /// ran on until the evening would hide it from every decision. The fear need not come from the
    /// scene: a person can bring it into the scene, and nothing interrupts them while the scene
    /// holds them. So call it after `release`, with everybody released.
    pub(super) fn act_on_fear(
        &mut self,
        s: &mut Scene,
        released: impl IntoIterator<Item = PersonId>,
        at: Instant,
    ) {
        let raised = std::mem::take(&mut s.hazards.raised);
        let mut who: BTreeSet<PersonId> = released.into_iter().collect();
        // The scene end also stores the fear of people who are no longer in the scene.
        who.extend(raised.iter().filter_map(|e| e.actor()));
        let who: Vec<PersonId> = who.into_iter().collect();
        self.log_sim(raised.into_iter().map(we_sim::SimEvent::Mind).collect());
        we_sim::hazards::break_off(&mut self.st, &self.or, at, &who);
    }

    /// A link error stopped scene `id` (w2 3.1: never swallowed, the scene fails loudly): the
    /// failure is logged (`SceneFailed`) and kept for the step report, and the scene closes at
    /// once with the end [`SCENE_FAILED`]. The moment in progress is not resolved.
    /// An engine error of the close itself (its log fingerprint) is returned.
    pub(crate) fn fail_scene(
        &mut self,
        id: SceneId,
        e: &we_links::LinkError,
    ) -> Result<(), EngineError> {
        self.note_failure(id, e);
        self.close_scene(id, SCENE_FAILED, None)
    }

    pub(super) fn note_failure(&mut self, id: SceneId, e: &we_links::LinkError) {
        self.emit(WorldEvent::SceneFailed {
            scene: id,
            link: e.link,
            point: e.point,
            error: e.cause.clone(),
        });
        self.failures.push(crate::engine::SceneFailure::of(id, e));
    }
}

/// The actors woken in these scene events (w2 2.4 `Woke`), each with the cause for his body.
pub(super) fn woken(
    events: &[we_links::scene::SceneEvent],
    cause: impl Fn(ActorId) -> we_body::types::Cause,
) -> Vec<(ActorId, we_body::types::Cause)> {
    events
        .iter()
        .filter(|e| e.kind == we_links::scene::SceneEventKind::Woke)
        .filter_map(|e| e.actor)
        .map(|a| (a, cause(a)))
        .collect()
}

/// What woke a sleeper at the perceive point: a sound he heard, else he was shaken awake (a
/// vibration, w2 3.10).
pub(super) fn waking_cause(percepts: Option<&Vec<Percept>>) -> we_body::types::Cause {
    let heard = percepts.is_some_and(|l| {
        l.iter()
            .any(|x| matches!(x.level, we_contracts::scales::PerceptLevel::Hearing(_)))
    });
    if heard {
        we_body::types::Cause::Sound
    } else {
        we_body::types::Cause::Forced
    }
}

/// The outcome row of a controller's move for the scene log. `undone`: his free act came to nothing.
pub(super) fn log_outcome(v: &OutcomeView, undone: bool) -> Outcome {
    let done = !undone
        && matches!(
            v.feel,
            Feel::Done | Feel::DoneSlow | Feel::Partial | Feel::Going
        );
    let code = v.verb.as_str().to_string();
    let verdict = if done {
        Verdict::accept(None, None)
    } else {
        match CodeKey::new(format!("stage.{}", kind_code(&v.feel))) {
            Ok(c) => Verdict::refuse(c, None, None),
            Err(_) => Verdict::accept(None, None),
        }
    };
    Outcome {
        done: done && verdict.ok,
        n: 0,
        verdict,
        check: None,
        degree: v.degree,
        cost: Cost::default(),
        effects: Vec::new(),
        event: SimpleValue::new(serde_json::Value::String(code)).unwrap_or(SimpleValue::NULL),
        seq: None,
    }
}

/// The scene log handed to the links at the end (w3 2): None when the end is not a valid code;
/// an error when the scene's fingerprint cannot be computed.
pub(super) fn scene_log(
    run: &SceneRun,
    end: &str,
    fight_reason: Option<FightEndReason>,
) -> Result<Option<SceneLog>, EngineError> {
    let kind: Option<EndKind> = serde_json::from_value(serde_json::Value::String(end.into())).ok();
    let end = match kind {
        Some(k) => SceneEnd::Kind(k),
        None => match CodeKey::new(format!("world.{end}")) {
            Ok(code) => SceneEnd::Fault(code),
            Err(_) => return Ok(None),
        },
    };
    let fight_end = matches!(
        end,
        SceneEnd::Kind(EndKind::Parted | EndKind::Fled | EndKind::Won | EndKind::BothOut)
    );
    let mut moments = run.log.clone();
    moments.truncate(run.spec.max_moments as usize);
    Ok(Some(SceneLog {
        spec: run.spec.clone(),
        moments,
        end,
        fingerprint: moment_print(&run.scene)?,
        fight_reason: if fight_end { fight_reason } else { None },
    }))
}

/// Fingerprint of a scene after a moment: clock, positions and vital flags of the cast. A scene
/// that cannot be serialized has no fingerprint: the canon error is returned.
pub(crate) fn moment_print(s: &Scene) -> Result<Hash128, EngineError> {
    let rows: Vec<(ActorId, i64, i64, bool, bool)> = s
        .actors
        .iter()
        .map(|(a, x)| {
            (
                *a,
                x.pos.map_or(i64::MIN, |p| (p.x * 1000.0).round() as i64),
                x.pos.map_or(i64::MIN, |p| (p.y * 1000.0).round() as i64),
                x.alive,
                x.able(),
            )
        })
        .collect();
    canon::to_canon_bytes(&(s.moment, s.minute, rows))
        .map(|b| canon::hash128(&b))
        .map_err(|e| EngineError::Snapshot(format!("scene moment fingerprint: {e}")))
}
