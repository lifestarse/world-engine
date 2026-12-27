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
    /// daily pass, drops the old plan (`act_on_fear`).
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
            self.pursuit_of(&run)
        } else {
            None
        };
        let log = scene_log(&run, end, fight_reason)?;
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
        let fx = std::mem::take(&mut run.scene.effects);
        self.apply_link_effects(&fx, at);
        let cast: Vec<ActorId> = self
            .st
            .scenes
            .get(id)
            .map(|s| s.cast.clone())
            .unwrap_or_default();
        let mut cast_persons: BTreeSet<PersonId> =
            run.scene.actors.keys().filter_map(|a| a.person()).collect();
        // The long acts of the cast end with the scene: outside a scene no clock advances them.
        let mut busy: BTreeSet<ActorId> = run.busy.keys().copied().collect();
        busy.extend(run.scene.actors.keys().copied());
        self.with_open_gear(|e| {
            for a in busy {
                e.interrupt_acts_of(a, Some(&run), at);
            }
        });
        run.busy.clear();
        let mut released: Vec<PersonId> = Vec::new();
        for a in cast {
            let Some(pid) = a.person() else { continue };
            cast_persons.insert(pid);
            if self
                .st
                .people
                .get(pid)
                .is_some_and(|p| p.scene_held == Some(id))
            {
                self.release(a, None, at);
                released.push(pid);
            }
        }
        self.act_on_fear(&mut run.scene, released, at);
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
        Ok(())
    }

    /// Automatic scene opening (w3 8.10), checked on the hour grid for Active sites: people of
    /// hostile stances at one place open a fight scene; a body in a water place opens a water scene.
    pub(crate) fn auto_scenes(&mut self) {
        let now = self.st.now;
        let mut by_place: BTreeMap<(SiteId, PlaceId), Vec<PersonId>> = BTreeMap::new();
        for (pid, p) in self.st.people.iter() {
            if !p.core.alive || p.body.is_none() || p.scene_held.is_some() {
                continue;
            }
            if !self
                .st
                .sites
                .get(p.core.site)
                .is_some_and(|s| s.lod == Lod::Active)
            {
                continue;
            }
            let Some(g) = self.graphs.get(&p.core.site) else {
                continue;
            };
            let Some(here) = self
                .st
                .whereabouts
                .place_of(ActorId::Person(pid))
                .filter(|h| g.place(*h).is_some())
            else {
                continue;
            };
            by_place.entry((p.core.site, here)).or_default().push(pid);
        }
        let mut plans: Vec<AutoPlan> = Vec::new();
        for ((site, place), who) in &by_place {
            let water = self
                .graphs
                .get(site)
                .and_then(|g| g.place(*place))
                .is_some_and(|p| p.medium == PlaceMedium::Water);
            if water {
                let cast: Vec<(PersonId, Option<u64>)> =
                    who.iter().take(AUTO_CAST_MAX).map(|p| (*p, None)).collect();
                plans.push((SceneKind::Water, *place, cast, "body.in_water".into()));
                continue;
            }
            if who.len() < 2 || who.len() > AUTO_PLACE_MAX {
                continue;
            }
            // A death risk with someone at hand (w3 8.10): the one at risk leads, the others are
            // seconds (\[NEW\]: a daily scene, the helpers act through the link menus).
            let at_risk = who.iter().copied().find(|pid| {
                self.st
                    .people
                    .get(*pid)
                    .and_then(|p| p.body.as_ref())
                    .is_some_and(|b| {
                        let rows: Vec<(u8, bool, f64)> = b
                            .wounds
                            .iter()
                            .map(|w| (w.severity, we_body::bleeding::bleeding_active(w), w.age_s))
                            .collect();
                        moment::death_risk(b.vit.alive, b.vit.loc_cause.is_some(), &rows)
                    })
            });
            if let Some(r) = at_risk {
                let mut cast: Vec<(PersonId, Option<u64>)> = vec![(r, None)];
                cast.extend(
                    who.iter()
                        .filter(|p| **p != r)
                        .take(AUTO_CAST_MAX - 1)
                        .map(|p| (*p, None)),
                );
                plans.push((SceneKind::Daily, *place, cast, "body.death_risk".into()));
                continue;
            }
            let mut pair: Option<(PersonId, PersonId)> = None;
            'outer: for (i, a) in who.iter().enumerate() {
                for b in who.iter().skip(i + 1) {
                    if we_sim::polity::stance(&self.st, *a, *b) == we_sim::polity::Stance::Enemy {
                        pair = Some((*a, *b));
                        break 'outer;
                    }
                }
            }
            let Some((a, b)) = pair else { continue };
            // Sides: 1 = with a, 2 = with b, others unaligned.
            let mut cast: Vec<(PersonId, Option<u64>)> = vec![(a, Some(1)), (b, Some(2))];
            for p in who
                .iter()
                .filter(|p| **p != a && **p != b)
                .take(AUTO_CAST_MAX - 2)
            {
                let side = if we_sim::polity::stance(&self.st, a, *p) == we_sim::polity::Stance::Own
                {
                    Some(1)
                } else if we_sim::polity::stance(&self.st, b, *p) == we_sim::polity::Stance::Own {
                    Some(2)
                } else {
                    None
                };
                cast.push((*p, side));
            }
            plans.push((SceneKind::Fight, *place, cast, "stance.enemy".into()));
        }
        for (kind, place, cast, trigger) in plans {
            let first = cast.first().map(|c| c.0 .0).unwrap_or(0);
            let Ok(key) = SceneKey::new(format!(
                "auto.{}.m{}.p{}",
                kind_code(&kind),
                now.minute().0,
                first
            )) else {
                continue;
            };
            let roles: Vec<CastRole> = cast
                .iter()
                .enumerate()
                .map(|(i, (p, side))| CastRole {
                    actor: ActorId::Person(*p),
                    tier: if i == 0 || (kind == SceneKind::Fight && i < 2) {
                        CastTier::Lead
                    } else {
                        CastTier::Second
                    },
                    side: side.map(we_contracts::keys::SideId),
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect();
            let spec = SceneSpec {
                key,
                kind,
                place,
                start: now,
                step: SceneSpec::default_step(kind),
                cast: roles,
                ends: Vec::new(),
                max_moments: self.cfg.scene.auto_max_moments,
                beats: Vec::new(),
            };
            if let Err(e) = self.open_scene_inner(spec, Some(trigger)) {
                self.gap("world.scene.auto", e.to_string());
            }
        }
    }
}

/// \[NEW\] The link actions that are speech (w2 3.9): the act, the line voiced when the actor gives
/// no words of his own (like [`stage::act_line`], it only fills the text slot) and the volume.
/// None = the action is no speech.
pub(in super::super) fn link_words(action: ActionId) -> Option<(SpeechAct, &'static str, Volume)> {
    Some(match action {
        ActionId::Order => (
            SpeechAct::Order,
            stage::act_line(SpeechAct::Order),
            Volume::Normal,
        ),
        ActionId::Hearten => (SpeechAct::Statement, "Take heart!", Volume::Loud),
        ActionId::Hold => (SpeechAct::Order, "Hold fast!", Volume::Loud),
        ActionId::Charge => (SpeechAct::Order, "Charge!", Volume::Loud),
        ActionId::Incite => (SpeechAct::Request, "Rise with me!", Volume::Loud),
        ActionId::Intimidate => (
            SpeechAct::Threat,
            stage::act_line(SpeechAct::Threat),
            Volume::Loud,
        ),
        _ => return None,
    })
}

/// The scene copy of an actor follows his world body (w3 3.15: the body owns blood and
/// consciousness). `posture`: the body's posture too; that of a fighter on land is the fight's.
pub(in super::super) fn follow_body(x: &mut SceneActor, b: &we_body::body::Body, posture: bool) {
    x.alive = x.alive && b.vit.alive;
    x.asleep = b.asleep();
    x.unconscious = b.vit.loc_cause.is_some();
    if b.pain.is_finite() {
        x.pain = we_body::pain::pain01(b.pain);
    }
    if b.blood.lost_l.is_finite() {
        x.sheet.blood_lost_l = x.sheet.blood_lost_l.max(b.blood.lost_l);
    }
    if posture {
        x.posture = b.posture;
    }
}

/// Felt kind of a fight contact code (w3 3.12.2).
pub(crate) fn felt_kind(code: &str) -> FeltKind {
    match code {
        "grabbed" | "kept" | "kept_failed" | "wrested" | "dragged" | "drag_moved" => FeltKind::Grab,
        "hit" | "free_strike" | "beast_attack" => FeltKind::Hit,
        "pushed" => FeltKind::Push,
        _ => FeltKind::Touch,
    }
}

/// The actors woken in these scene events (w2 2.4 `Woke`), each with the cause for his body.
pub(in super::super) fn woken(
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
pub(in super::super) fn waking_cause(percepts: Option<&Vec<Percept>>) -> we_body::types::Cause {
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

/// Steps a body that is behind `at` up to it, at the mean MET logged since its last step (as the
/// daily step would have done). The logged minutes are spent either way.
pub(in super::super) fn catch_up_body(
    p: &mut we_sim::Person,
    at: Instant,
    env: &we_contracts::body::BodyEnv,
    ctx: &we_body::body::StepCtx,
    params: &we_body::params::BodyParams,
    evs: &mut Vec<we_body::types::BodyEvent>,
) {
    let (met_min, cover) = (
        std::mem::take(&mut p.ext.met_min),
        std::mem::take(&mut p.ext.met_cover_min),
    );
    let lag = at.since(p.cursor).as_seconds_f64();
    let Some(b) = p.body.as_mut() else { return };
    if lag > 0.0 {
        let act = we_body::body::BodyAction {
            met: we_sim::daily::mean_met(met_min, cover, lag / 60.0),
            ..we_body::body::BodyAction::default()
        };
        b.step(lag, env, &act, ctx, params, evs);
        p.cursor = at;
    }
}

/// A body event as the row `tell_body_events` reads: whose, kind code, cause code.
pub(in super::super) fn body_cue_row(
    a: ActorId,
    e: &we_body::types::BodyEvent,
) -> (ActorId, String, Option<String>) {
    let (kind, cause) = body_event_codes(e);
    (a, kind, cause)
}

/// The outcome row of a controller's move for the scene log. `undone`: his free act came to nothing.
pub(in super::super) fn log_outcome(v: &OutcomeView, undone: bool) -> Outcome {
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
pub(in super::super) fn scene_log(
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

/// The fight's own end reason (we-fight outcome over the scene's fight state), if it ended.
pub(crate) fn fight_reason(s: &Scene, hits: u32) -> Option<FightEndReason> {
    match we_links::fight::outcome_of(s, Some(hits))? {
        we_contracts::fight::FightOutcome::End(e) => Some(e.reason),
        _ => None,
    }
}

/// The fight options of an actor in a scene (`we_links::fight::options_of`): key and target actor.
/// Empty without a live fight or for someone outside it.
pub(crate) fn fight_options(s: &Scene, a: ActorId) -> Vec<(String, Option<ActorId>)> {
    we_links::fight::options_of(s, a)
        .into_iter()
        .map(|o| {
            (
                o.key.move_key().as_str().to_string(),
                o.target.as_ref().and_then(|t| t.actor()),
            )
        })
        .collect()
}

/// A stable text key of an actor for RNG sub-streams: `p<id>` or `c<id>`.
pub(crate) fn actor_key(a: ActorId) -> String {
    match a {
        ActorId::Person(p) => format!("p{}", p.0),
        ActorId::Creature(c) => format!("c{}", c.0),
    }
}

/// The quarry and the chasers of a chase scene (\[NEW\]): the quarry is the side of the first
/// cast role (the fled side of a pursuit); everyone present on another side chases. Without
/// sides the first cast member is the quarry.
pub(crate) fn chase_sides(run: &SceneRun) -> (Vec<ActorId>, Vec<ActorId>) {
    let present = run.scene.present();
    let Some(first) = run.spec.cast.first() else {
        return (Vec::new(), Vec::new());
    };
    let side = run
        .scene
        .actors
        .get(&first.actor)
        .and_then(|x| x.side)
        .or(first.side);
    let is_quarry = |a: &ActorId| match side {
        Some(s) => run.scene.actors.get(a).and_then(|x| x.side) == Some(s),
        None => *a == first.actor,
    };
    let quarry = present.iter().copied().filter(|a| is_quarry(a)).collect();
    let chasers = present.iter().copied().filter(|a| !is_quarry(a)).collect();
    (quarry, chasers)
}

/// Living enemies of `a` in the fight within `a`'s engagement reach (w3 3.6.7 `noticed`), by id,
/// with `true` when also within arm's reach (a touch line; else a hearing line). Distances are
/// between body edges (centre distance less both body radii), as the fight's own reach test.
/// A viewer without a fight sheet or with an unknown reach gets no fallback (fight data gap);
/// an enemy off the arena is skipped.
pub(crate) fn fallback_targets(s: &Scene, a: ActorId) -> Vec<(ActorId, bool)> {
    let Some(st) = s.fight.as_ref() else {
        return Vec::new();
    };
    if !st.bodies.contains_key(&a) {
        return Vec::new();
    }
    let Some((Some(reach), arm)) = we_links::fight::with_cx(s, |cx, st| {
        (
            we_fight::predicates::melee_reach(cx, st, a).value(),
            we_fight::predicates::arm_reach(cx, st, a).value(),
        )
    }) else {
        return Vec::new();
    };
    let Some(me) = s.actors.get(&a) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in we_fight::predicates::enemies(st, a) {
        let Some(x) = s.actors.get(&e).filter(|x| x.alive && x.pos.is_some()) else {
            continue;
        };
        let Some(d) = s.dist(a, e) else { continue };
        let edge = (d - me.r_body() - x.r_body()).max(0.0);
        if edge <= reach + 1e-9 {
            out.push((e, arm.is_some_and(|r| edge <= r + 1e-9)));
        }
    }
    out
}
