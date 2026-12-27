use super::*;

impl<S: EventStore> Engine<S> {
    /// The order in which the present actors of a moment act (w3 3.12 step 1) on the decisions
    /// taken for them. One reading of the outside serves all their acts, and there is none when no
    /// act is timed or the scene has a point of its own.
    pub(in super::super) fn moment_order(
        &self,
        run: &SceneRun,
        decided: &BTreeMap<ActorId, crate::control::Pending>,
        at: Instant,
    ) -> Vec<ActorId> {
        let outside =
            LazyCell::new(|| we_sim::sky::outside_body_env(&self.st, &self.or, run.site, at));
        let rows: Vec<(ActorId, f64, f64)> = run
            .scene
            .present()
            .into_iter()
            .map(|a| {
                let secs = decided.get(&a).map_or(0.0, |p| {
                    self.pending_seconds(run, a, p, at, || (*outside).clone())
                });
                (a, self.reaction_of(a, at), secs)
            })
            .collect();
        stage::resolve_order(&rows)
    }

    /// Applies a link action of `a` (w3 3.12 "link verb row": own feel, public aside). Its public
    /// event goes to the scene log and to `deeds`, the events of the moment. An action that is
    /// speech ([`link_words`]) is said aloud: with the actor's own words `said`, else with its
    /// line, and no louder than his body lets him. Who has no breath for the first word, or cannot
    /// speak for another reason (the link refuses with `NoWords` and hands no speech over), says
    /// nothing, so nobody is addressed.
    pub(in super::super) fn apply_link(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        a: ActorId,
        action: ActionId,
        target: &Target,
        said: Option<Say>,
        deeds: &mut Vec<SceneEvent>,
    ) -> Result<LinkMove, we_links::LinkError> {
        let words = link_words(action);
        let mut intent = we_links::scene::Intent::new(action, target.clone());
        if let Some((_, line, volume)) = words {
            let (text, volume) = said
                .as_ref()
                .map_or((line, volume), |(t, v, _)| (t.0.as_str(), *v));
            let (budget, volume) = self.voice(a, run.spec.step_seconds(), volume);
            if stage::fit_speech(text, budget, self.cfg.scene.say_over).is_none() {
                self.emit(WorldEvent::MoveFailed {
                    scene: id,
                    actor: a,
                    cause: "speech.no_breath".into(),
                });
                return Ok(LinkMove {
                    feel: Feel::Refused,
                    refused: true,
                    say: None,
                });
            }
            // The listeners the link asks are those who hear these words.
            intent.volume = Some(volume);
        }
        if matches!(action, ActionId::Draw | ActionId::Stow) {
            // Hand work does not ask what is under the feet.
            let (at, ground) = (run.next_time(), we_body::locomotion::MoveEnv::default());
            let reaction_ms = self.reaction_of(a, at);
            let timing = we_links::timing::PersonTiming::new(
                &self.st,
                &self.or,
                a,
                at,
                &ground,
                reaction_ms,
            );
            intent.hands = timing.map(|t| t.hand_seconds());
        }
        let res = self.links.apply(&mut run.scene, a, &intent)?;
        if !res.done {
            let cause = res
                .reason
                .as_ref()
                .map(kind_code)
                .unwrap_or_else(|| "refused".into());
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: a,
                cause,
            });
        }
        let refused = !res.done && res.feel == Some(Feel::Refused);
        let feel = res
            .feel
            .unwrap_or(if res.done { Feel::Done } else { Feel::Refused });
        if let Some(kind) = res.public {
            let ev = SceneEvent::new(kind, Some(a), run.scene.moment).on(res.target);
            deeds.push(run.scene.emit(ev));
        }
        let mute = words.is_some() && matches!(res.reason, Some(PortFail::NoWords));
        let say = match (res.delegate, words, said) {
            // The link found that he cannot speak: his own words stay unsaid too. (Words that were
            // said, but that nobody could take in, have the same reason and come with the speech.)
            (None, _, _) if mute => None,
            (None, _, said) | (Some(Delegate::Speech { .. }), _, said @ Some(_)) => said,
            (Some(Delegate::Speech { volume }), Some((act, line, _)), None) => {
                Some((SpeechText(line.to_string()), volume, act))
            }
            (Some(d), _, said) => {
                // No link hands these over today; one that does needs its path here.
                self.gap("world.scene.link_delegate", format!("{action:?} {d:?}"));
                said
            }
        };
        Ok(LinkMove { feel, refused, say })
    }

    /// Seconds of a decided act for the resolve order (w3 3.12 step 1 `action_seconds(verb)`,
    /// s06 3.23): the timed body action of the verb, walked with the carried gear on the ground and
    /// in the light of the scene, plus the syllables of the speech; 0 when the verb is not a timed
    /// action and nothing is said, or the body is unknown. `outside` is the body environment
    /// outside at `at`, read only for a timed act in a scene without a point of its own.
    pub(crate) fn pending_seconds(
        &self,
        run: &SceneRun,
        a: ActorId,
        p: &crate::control::Pending,
        at: Instant,
        outside: impl FnOnce() -> we_contracts::body::BodyEnv,
    ) -> f64 {
        let verb = match &p.kind {
            MenuKind::Link { action, .. } => kind_code(action),
            MenuKind::Fight { key, .. } => key.clone(),
            MenuKind::World { verb, .. } => verb.clone(),
            MenuKind::Go { .. } | MenuKind::Leave { .. } => "go".into(),
            MenuKind::Free { frame } => frame.class.as_str().to_string(),
            MenuKind::Wait | MenuKind::Continue => String::new(),
        };
        let timed = stage::action_kind(&verb);
        if timed.is_none() && p.say.is_none() {
            return 0.0;
        }
        let Some(pid) = a.person() else { return 0.0 };
        let Some(b) = self.st.people.get(pid).and_then(|x| x.body.as_ref()) else {
            return 0.0;
        };
        let ground = ground_in(&run.scene, b, outside);
        let reaction_ms = self.reaction_of(a, at);
        let Some(t) =
            we_links::timing::PersonTiming::new(&self.st, &self.or, a, at, &ground, reaction_ms)
        else {
            return 0.0;
        };
        // Not the port method: an act he cannot do is resolved last, not first.
        let mut s = timed.map_or(0.0, |k| t.kind_seconds(&k));
        if let Some((text, _, _)) = &p.say {
            let n = stage::syllables(&text.0);
            s += t.kind_seconds(&we_body::timing::ActionKind::Syllables { n });
        }
        if s.is_finite() {
            s.max(0.0)
        } else {
            f64::MAX
        }
    }

    /// Reaction time of an actor for the resolve order, ms (w3 3.12 step 1): 240 / reaction
    /// capacity of the body; no body -> last.
    pub(in super::super) fn reaction_of(&self, a: ActorId, at: Instant) -> f64 {
        let Some(pid) = a.person() else {
            return f64::INFINITY;
        };
        let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
            return f64::INFINITY;
        };
        let ctx = self.st.step_ctx(pid, at);
        stage::reaction_ms(b.caps(&ctx, &self.or.body).reaction)
    }

    /// Tie shifts of the perceived deeds of a moment (w3 3.12.5): one appraisal per perceiving
    /// person in his role; the actor is who the perceiver saw (the true actor: perception of the
    /// fight does not misattribute deeds). \[NEW\] no base ties (NoBases).
    pub(in super::super) fn tie_shifts(
        &mut self,
        id: SceneId,
        rows: &[moment::FightRow],
        after: &BTreeMap<ActorId, Vec<Percept>>,
        present: &[ActorId],
        at: Instant,
    ) {
        for d in moment::tie_deeds(rows, Some(after), present) {
            self.emit(WorldEvent::TieDeed {
                scene: id,
                deed: kind_code(&d.deed),
                actor: d.actor,
                perceivers: d.perceivers.iter().map(|p| p.0).collect(),
            });
            let Some(ap) = d.actor.person() else { continue };
            for (v, role) in &d.perceivers {
                let Some(vp) = v.person() else { continue };
                let day_min = self.st.clock_of(vp).local(at).day_minutes;
                let deed = we_mind::person::ties::PerceivedDeed {
                    kind: d.deed,
                    actor: Some(ap),
                    perceived_by: vec![vp],
                    with: None,
                    scale: 1.0,
                };
                let _ = we_mind::person::ties::apply_perceived(
                    &mut self.st.ties,
                    vp,
                    &deed,
                    *role,
                    at.minute().0,
                    &we_mind::person::ties::NoBases,
                    day_min,
                    &self.or.mind.ties,
                );
            }
        }
    }

    /// Wakes the bodies of those the perceive point of the moment at `at` woke (w2 3.10), before the
    /// decisions are asked for: acts, menus and reaction times read the body. What the
    /// controllers felt or heard of it joins the inbox of the decision they now owe.
    pub(in super::super) fn wake_before_inputs(
        &mut self,
        id: SceneId,
        woken: &[(ActorId, we_body::types::Cause)],
        at: Instant,
    ) {
        if woken.is_empty() {
            return;
        }
        let Some(run) = self.scenes.remove(&id) else {
            return;
        };
        let mut inbox: BTreeMap<ActorId, Inbox> = BTreeMap::new();
        self.wake_bodies(&run, id, woken, at, &run.percepts, &mut inbox);
        self.scenes.insert(id, run);
        for s in self.sessions.values_mut() {
            if let Some(b) = inbox.remove(&ActorId::Person(s.person)) {
                s.inbox.felt.extend(b.felt);
                s.inbox.heard.extend(b.heard);
            }
        }
    }

    /// The links wake the scene copy of a sleeper; the sleep itself belongs to the body (w3 3.15),
    /// and the body tick copies it back into the scene. So each body of `woken` is caught up to
    /// `at` and woken there, with its sleep inertia and its Woke event. An unconscious body
    /// does not wake from a sound or a touch. The end of the sleep that was broken off holds nobody
    /// any longer: who is woken is free from that minute on, once the scene lets him go
    /// (DECISIONS.md 35).
    pub(in super::super) fn wake_bodies(
        &mut self,
        run: &SceneRun,
        id: SceneId,
        woken: &[(ActorId, we_body::types::Cause)],
        at: Instant,
        percepts: &BTreeMap<ActorId, Vec<Percept>>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        if woken.is_empty() {
            return;
        }
        let outside = self.outside_of_bodies(run, at);
        let params = self.or.body.clone();
        let mut cues: Vec<(ActorId, String, Option<String>)> = Vec::new();
        for (a, cause) in woken {
            let Some(pid) = a.person() else { continue };
            let ctx = self.st.step_ctx(pid, at);
            let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
                continue;
            };
            let env = body_env_in(&run.scene, b, || outside.clone());
            let Some(p) = self.st.people.get_mut(pid).filter(|p| p.core.alive) else {
                continue;
            };
            let mut evs = Vec::new();
            catch_up_body(p, at, &env, &ctx, &params, &mut evs);
            let mut held_until = None;
            if let Some(b) = p.body.as_mut().filter(|b| b.vit.conscious() && b.asleep()) {
                b.wake(*cause, &ctx, &params, &mut evs);
                let minute = at.minute().0;
                let old = p.plan.busy_until;
                p.plan.busy_until = old.min(minute);
                p.ext.woke = p.ext.woke.min(minute);
                held_until = Some(old);
            }
            cues.extend(evs.iter().map(|e| body_cue_row(*a, e)));
            if held_until.is_some() {
                self.st.schedule_wake(pid, held_until);
            }
        }
        self.tell_body_events(id, &run.scene.present(), cues, percepts, inbox);
    }

    /// The outside of the site of a scene at `at`, for the bodies of its cast (`body_env_in`). It samples
    /// the terrain and the sun: it is read only for a scene without a point of its own, which is the only
    /// one that takes it.
    pub(in super::super) fn outside_of_bodies(
        &self,
        run: &SceneRun,
        at: Instant,
    ) -> we_contracts::body::BodyEnv {
        match run.scene.env {
            Some(_) => we_contracts::body::BodyEnv::default(),
            None => we_sim::sky::outside_body_env(&self.st, &self.or, run.site, at),
        }
    }

    /// The body tick of a moment (w3 3.12.4): the world bodies of the present cast advance in
    /// place to the end of the moment (scenes run in place, w3 8.1, so there is nothing to fold
    /// back on close). So does the body of who was on the arena when the moment `began` and whom the
    /// links have taken off it since: he can faint or die on the way out (DECISIONS.md 68). Who went in
    /// an earlier moment is not stepped here. The bodies stand at the moment start already (`catch_up`
    /// at the open and at an admission, `cast_to_moment` before the moment): what the moment did to
    /// them, a wound or a faint, runs for this moment only. Holds in water, doze, the scene copy of the
    /// body.
    pub(in super::super) fn body_tick(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        t_end: Instant,
        began: &[ActorId],
        fight_moves: &BTreeMap<ActorId, moment::MoveSpec>,
        verb_of: &BTreeMap<ActorId, String>,
        moves: &Moves,
        after: &BTreeMap<ActorId, Vec<Percept>>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        let water = run.water;
        let fighting: BTreeSet<ActorId> = run
            .scene
            .fight
            .as_ref()
            .map(|f| f.sides.keys().copied().collect())
            .unwrap_or_default();
        // The outside env samples the terrain and the sun: read once, and only for a scene without a
        // point of its own (`body_env_in`).
        let outside = match run.scene.env {
            Some(_) => we_contracts::body::BodyEnv::default(),
            None => {
                let (env, ground) =
                    we_sim::sky::outside_body_env_ground(&self.st, &self.or, run.site, at);
                // Outdoors that ground is the scene's: what is undecided in it is a gap, as in
                // `refresh_env`.
                if let Some(g) = ground.filter(|_| run.scene.light == Light::Outdoor) {
                    self.ground_gaps(&g);
                }
                env
            }
        };
        let params = self.or.body.clone();
        // 1. Holds in water (w3 3.12.4 step 1): fight moves hold / drag and the swim verbs that
        // hold another body (hold_on_water, tow_to_shore) with one target body. For holders in id
        // order the target is marked held for this step; a failure for any cause but
        // `not_in_water` is the body event `hold_failed{cause}`.
        if water {
            let mut holds: BTreeMap<ActorId, ActorId> = BTreeMap::new();
            for (holder, mv) in fight_moves {
                if let (true, Some(t)) = (matches!(mv.key.as_str(), "hold" | "drag"), mv.target) {
                    holds.insert(*holder, t);
                }
            }
            for (holder, rec) in moves {
                let swim_hold = rec.verb.as_deref().is_some_and(|v| {
                    matches!(v, "hold_on_water" | "tow_to_shore")
                        && moment::swim_of_verb(v).is_some()
                });
                if let (true, Target::Actor(t)) = (swim_hold, &rec.target) {
                    holds.entry(*holder).or_insert(*t);
                }
            }
            let mut held: BTreeSet<ActorId> = BTreeSet::new();
            for (holder, target) in holds {
                let in_water = |a: ActorId, st: &we_sim::WorldState| {
                    a.person()
                        .and_then(|p| st.people.get(p))
                        .and_then(|p| p.body.as_ref())
                        .is_some_and(|b| b.water.in_water)
                };
                let cause = if holder == target {
                    Some("self")
                } else if !in_water(holder, &self.st) || !in_water(target, &self.st) {
                    Some("not_in_water")
                } else if !run.scene.actors.get(&holder).is_some_and(|x| x.able()) {
                    Some("holder_unable")
                } else if held.contains(&target) {
                    Some("held_by_other")
                } else {
                    None
                };
                // The body's own reasons (we_body::care::hold_in_water: holder unable, too heavy
                // for the holder's lift and strength) follow the scene's.
                let cause = cause.or_else(|| {
                    let (hp, tp) = (holder.person()?, target.person()?);
                    let mut other = self.st.people.get_mut(tp)?.body.take()?;
                    let r = match self.st.people.get_mut(hp).and_then(|p| p.body.as_mut()) {
                        Some(hb) => {
                            we_body::care::hold_in_water(hb, &mut other, 0.0, 1000.0, &params)
                        }
                        None => we_body::care::HoldResult {
                            held: false,
                            mode: None,
                            fail: Some(we_body::care::HoldFail::HolderCannotAct),
                            need_n: 0.0,
                        },
                    };
                    if let Some(p) = self.st.people.get_mut(tp) {
                        p.body = Some(other);
                    }
                    match r.fail {
                        None => {
                            held.insert(target);
                            None
                        }
                        Some(we_body::care::HoldFail::NotInWater) => Some("not_in_water"),
                        Some(we_body::care::HoldFail::HolderCannotAct) => Some("holder_unable"),
                        Some(we_body::care::HoldFail::TooHeavy) => Some("too_heavy"),
                    }
                });
                match cause {
                    None => {}
                    Some("not_in_water") => {}
                    Some(c) => self.emit(WorldEvent::BodyEvent {
                        scene: id,
                        actor: holder,
                        kind: "hold_failed".into(),
                        cause: Some(c.into()),
                        seen_by: Vec::new(),
                    }),
                }
            }
        }
        // 2. Bodies by id.
        let cast: Vec<ActorId> = run
            .scene
            .actors
            .values()
            .filter(|x| x.pos.is_some() || began.contains(&x.id))
            .map(|x| x.id)
            .collect();
        let mut cues: Vec<(ActorId, String, Option<String>)> = Vec::new();
        let mut unfit: Vec<String> = Vec::new();
        for a in &cast {
            let Some(pid) = a.person() else { continue };
            let ctx0 = self.st.step_ctx(pid, at);
            let ctx = self.st.step_ctx(pid, t_end);
            let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
                continue;
            };
            let env = body_env_in(&run.scene, b, || outside.clone());
            let verb = verb_of.get(a).map(String::as_str);
            let extra_heat = run.scene.actors.get(a).map_or(0.0, |x| x.extra_heat_w);
            let bound = run.scene.actors.get(a).is_some_and(|x| x.bound);
            let fight_live = run.scene.fight_live();
            let head_under = self
                .st
                .people
                .get(pid)
                .and_then(|p| p.body.as_ref())
                .is_some_and(|b| {
                    let own = fight_moves.get(a).map(|m| m.key.as_str());
                    crate::upkeep::put_under(&run.scene, *a, b, own)
                });
            let Some(p) = self.st.people.get_mut(pid) else {
                continue;
            };
            if !p.core.alive {
                continue;
            }
            let mut evs = Vec::new();
            catch_up_body(p, at, &env, &ctx0, &params, &mut evs);
            let dt = t_end.since(p.cursor.max(at)).as_seconds_f64();
            let Some(b) = p.body.as_mut() else { continue };
            if dt > 0.0 {
                let mut act = we_body::body::BodyAction {
                    met: verb.and_then(moment::met_of_verb),
                    extra_heat_w: extra_heat,
                    threat: if fight_live { FIGHT_THREAT } else { 0.0 },
                    head_under,
                    ..we_body::body::BodyAction::default()
                };
                if !(fighting.contains(a) && !water) && !water {
                    act.posture = verb.and_then(moment::posture_of_verb);
                }
                if water {
                    if let Some(m) = verb.and_then(moment::swim_of_verb) {
                        act.swim = m;
                    }
                } else if bound && act.posture.unwrap_or(b.posture) == Posture::Stand {
                    // The bound do not stand (w2 2.9, `society::join`): the body sits as his scene
                    // copy does, which follows it from here on.
                    act.posture = Some(Posture::Sit);
                }
                b.step(dt, &env, &act, &ctx, &params, &mut evs);
                // Doze (involuntary sleep): not dead, not asleep, not in water.
                if b.vit.alive && !b.asleep() && !water {
                    let nv = b.needs_view(&ctx, &params);
                    let chance = we_body::sleep::involuntary_chance(
                        nv.sleepy_pm,
                        moment::doze_posture(verb, b.posture),
                        b.arousal.level,
                        &params,
                    );
                    // Keyed by the moment index and the actor's stable id (w3 B2 fixed).
                    let roll = run
                        .scene
                        .rng
                        .sub(format!("doze:{}:m{}", actor_key(*a), run.scene.moment))
                        .below("roll".to_string(), 100)
                        + 1;
                    if chance > 0.0 && (roll as f64) <= chance * 100.0 {
                        b.fall_asleep(None, None, &ctx, &mut evs);
                    }
                }
            }
            unfit.extend(we_sim::daily::wound_row_gap(*a, b));
            p.cursor = p.cursor.max(t_end);
            // The scene copy follows the body (w3 3.15: the body owns blood and consciousness).
            if let Some(x) = run.scene.actors.get_mut(a) {
                follow_body(x, b, !fighting.contains(a) || water);
            }
            cues.extend(evs.iter().map(|e| body_cue_row(*a, e)));
        }
        // A wound outside the schema is a gap of the world (w1 3.15 c), as in the daily tick, which
        // leaves the bodies held by a scene alone.
        for about in unfit {
            self.gap(we_sim::daily::WOUND_ROW_GAP, about);
        }
        // Who fell asleep or woke in this step: his sleep phase follows the body too.
        we_links::population::load_sleep(&mut run.scene, &self.st);
        // The fight sheets follow the bodies (w3 3.15 sync_fight_sheets).
        self.sync_fight_sheets(run, t_end);
        // 3. Body events as perceived (w3 3.12.6).
        self.tell_body_events(id, &cast, cues, after, inbox);
    }
}
