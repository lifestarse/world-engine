//! Carries out a normalized intent: queued in a scene, or run at once in daily life with its walk, journey, door,
//! gesture and words.

use super::*;
use crate::dispatch::VerbAsk;
use we_contracts::actions::{Outcome, Verdict};
use we_contracts::control::{EntityRef, FactValue, Handle, SpeechContent, SpeechTo};
use we_contracts::effect::{Effect, Location};
use we_contracts::scales::NeedKey;
use we_contracts::scene::Addressee;
use we_contracts::simple::SimpleValue;

impl<S: EventStore> Engine<S> {
    /// Applies a normalized intent: in a scene it waits for the moment, in the daily mode it runs now.
    pub(crate) fn apply_intent(
        &mut self,
        c: ControllerId,
        intent: &Intent,
        issues: &[IntentIssue],
    ) {
        self.note_unknown_light(c);
        let Some(person) = self.sessions.get(&c).map(|s| s.person) else {
            return;
        };
        let age_y = self.speech_age(person);
        let Some(s) = self.sessions.get_mut(&c) else {
            return;
        };
        s.tick += 1;
        let kind = match &intent.choice {
            Choice::Move(id) => s
                .menu
                .iter()
                .find(|m| m.id == *id)
                .map(|m| m.kind.clone())
                .unwrap_or(MenuKind::Wait),
            Choice::Wait => MenuKind::Wait,
            Choice::Continue => MenuKind::Continue,
            Choice::Free(frame) => MenuKind::Free {
                frame: frame.clone(),
            },
        };
        let say = intent.speech.as_ref().map(|sp| {
            // Speech that came without words is voiced by the act's fixed line
            // (stage::act_line) rather than silently dropped.
            let t = sp
                .text
                .clone()
                .filter(|t| !t.0.trim().is_empty())
                .unwrap_or_else(|| SpeechText(crate::stage::act_line(sp.act, age_y).to_string()));
            (t, sp.volume, sp.act)
        });
        let actor_of = |r: EntityRef| match r {
            EntityRef::Known(h) | EntityRef::Stranger(h) => match s.resolve(h.0) {
                Some(HKey::Actor(a)) => Some(a),
                _ => None,
            },
            _ => None,
        };
        let speech_to = intent.speech.as_ref().and_then(|sp| sp.to.as_ref());
        let to = match speech_to {
            Some(SpeechTo::One(r)) => actor_of(*r),
            _ => None,
        };
        let mut rest = PendingRest {
            issues: issues.to_vec(),
            manner: intent.manner,
            gesture: intent
                .gesture
                .as_ref()
                .map(|g| (g.kind, g.toward.and_then(actor_of))),
            toward: intent.toward.and_then(actor_of),
            group: match speech_to {
                Some(SpeechTo::Group(g)) => Some(*g),
                _ => None,
            },
            what: None,
        };
        let content = intent.speech.as_ref().and_then(|sp| sp.content.as_ref());
        rest.what = content.and_then(|x| self.said_what(c, person, x));
        let empty_words = content.is_some() && rest.what.is_none();
        let in_scene = self
            .st
            .people
            .get(person)
            .is_some_and(|p| p.scene_held.is_some());
        self.answered(c);
        if in_scene {
            if empty_words {
                rest.issues.push(IntentIssue::ContentUnused);
            }
            if let Some(s) = self.sessions.get_mut(&c) {
                s.rest = rest;
                s.pending = Some(Pending { kind, say, to });
            }
            return;
        }
        if empty_words {
            // The words are still said, but nobody could act on what they were to mean.
            if let (Ok(verb), Some(s)) = (VerbKey::new("speak"), self.sessions.get_mut(&c)) {
                s.inbox.results.push(OutcomeView {
                    verb,
                    feel: Feel::Refused,
                    degree: None,
                    refusal: Some(RefuseReason::Unclear),
                    issues: vec![IntentIssue::ContentUnused],
                });
            }
        }
        // A call without words of his own is a cry for help, as in a scene.
        let calls = matches!(&kind, MenuKind::Free { frame } if frame.class.as_str() == crate::observe::CALL_CLASS);
        let say = say.or_else(|| {
            let act = we_contracts::scales::SpeechAct::Request;
            let line = SpeechText(crate::stage::act_line(act, age_y).to_string());
            calls.then_some((line, Volume::Shout, act))
        });
        // The words are said where he stands now, before the act takes him anywhere.
        let talked = say.is_some();
        if let Some((text, volume, act)) = say {
            let to = to
                .map(Addressee::Person)
                .or(rest.group.map(Addressee::Group));
            self.say_daily(person, &text, volume, act, to.as_ref(), rest.what.as_ref());
        }
        if let Some((g, to)) = rest.gesture {
            self.gesture_daily(c, person, g, to);
        }
        // A long act goes on when he says so, begins it anew or only speaks; anything else breaks it off.
        let me = ActorId::Person(person);
        let at_work = self.st.acts.procs_of(None, Some(me), true);
        if let Some(cls) = at_work.first().map(|p| p.plan.frame.cls.clone()) {
            let on = match &kind {
                MenuKind::Continue => true,
                MenuKind::Wait => talked,
                MenuKind::Free { frame } => frame.class == cls,
                _ => false,
            };
            if let Some(left) = self.act_left_min(person).filter(|_| on) {
                self.busy(person, left);
                return;
            }
            self.interrupt_acts_of(me, None, self.st.now);
        }
        let now = self.st.now;
        // A free frame that wears `MenuKind::Free` is not a wait. A walk, a meal or work is not broken off by
        // words.
        let waits = matches!(kind, MenuKind::Wait | MenuKind::Continue)
            && !matches!(intent.choice, Choice::Free(_));
        let mut minutes: i64 = 1;
        let mut result: Option<OutcomeView> = None;
        // A way out that is refused costs the minute.
        let stays = |refusal: Option<RefuseReason>| {
            VerbKey::new("go").ok().map(|verb| OutcomeView {
                verb,
                feel: Feel::Refused,
                degree: None,
                refusal,
                issues: issues.to_vec(),
            })
        };
        // A row of the menu can be a frame too: it names the food he eats, cooks or buys.
        let frame = match (&intent.choice, &kind) {
            (Choice::Free(frame), _) | (_, MenuKind::Free { frame }) => Some(frame.clone()),
            _ => None,
        };
        if let Some(frame) = &frame {
            let mut refused = None;
            if let Some((key, victim)) = self.fight_of(c, person, frame) {
                match self.start_fight(c, person, key, victim) {
                    // The scene has him now; his first move waits in the session.
                    Ok(()) => return,
                    Err(e) => {
                        self.gap("world.acts.fight", e.to_string());
                        refused = Some(RefuseReason::ThingNone);
                    }
                }
            }
            if refused.is_some() {
                result = VerbKey::new(frame.class.as_str())
                    .ok()
                    .map(|verb| OutcomeView {
                        verb,
                        feel: Feel::Refused,
                        degree: None,
                        refusal: refused,
                        issues: issues.to_vec(),
                    });
            } else {
                let r = self.dispatch_free(c, person, frame, rest.manner);
                let mut issues = issues.to_vec();
                if rest.manner.is_some()
                    && !self.takes_manner(&frame.class)
                    && !issues.contains(&IntentIssue::MannerUnused)
                {
                    issues.push(IntentIssue::MannerUnused);
                }
                minutes = r.minutes.max(1);
                // One that goes on is told when it is over (`daily_acts`).
                let told = !r.going || !issues.is_empty();
                result = VerbKey::new(&r.verb)
                    .ok()
                    .filter(|_| told)
                    .map(|verb| OutcomeView {
                        verb,
                        feel: r.feel,
                        degree: r.degree,
                        refusal: r.refusal,
                        issues,
                    });
            }
        } else {
            match kind {
                MenuKind::World { verb, .. }
                    if crate::observe::SAFE_VERBS.contains(&verb.as_str()) =>
                {
                    // A safe verb (look around, listen, be silent) changes nothing: a minute passes.
                    minutes = 1;
                    result = VerbKey::new(&verb).ok().map(|v| OutcomeView {
                        verb: v,
                        feel: Feel::Done,
                        degree: None,
                        refusal: None,
                        issues: issues.to_vec(),
                    });
                }
                MenuKind::World { verb, target } => {
                    (minutes, result) =
                        self.daily_verb(person, &VerbAsk::of(&verb, target), issues);
                }
                MenuKind::Door { verb, place } => {
                    let door = TargetRef::Door(we_sim::marks::door_of(place));
                    (minutes, result) =
                        self.daily_verb(person, &VerbAsk::of(&verb, Some(door)), issues);
                }
                // A prisoner does not walk out, nor does who is held fast.
                MenuKind::Go { .. } | MenuKind::Leave { .. }
                    if we_sim::law::in_custody(&self.st, person) =>
                {
                    self.emit(WorldEvent::Acted {
                        person,
                        verb: "go".into(),
                        done: false,
                        minutes: 1,
                    });
                    result = stays(Some(RefuseReason::LawCustody));
                }
                MenuKind::Go { .. } | MenuKind::Leave { .. }
                    if we_sim::marks::held_fast(&self.st, person, self.st.now).is_some() =>
                {
                    self.emit(WorldEvent::Acted {
                        person,
                        verb: "go".into(),
                        done: false,
                        minutes: 1,
                    });
                    result = stays(Some(RefuseReason::BodyHeld));
                }
                MenuKind::Go { to } | MenuKind::Leave { to } => {
                    let way = self.set_out(person, to, now);
                    if let Ok(m) | Err(NoWay::Locked(m)) = way {
                        minutes = m.max(1);
                    }
                    self.emit(WorldEvent::Acted {
                        person,
                        verb: "go".into(),
                        done: way.is_ok(),
                        minutes: minutes as u32,
                    });
                    result = match way {
                        Ok(_) => stays(None).map(|r| OutcomeView {
                            feel: Feel::Done,
                            ..r
                        }),
                        // Who cannot walk there stays where he is, and so does everybody on a road nobody
                        // knows or behind a locked door: the attempt costs the minute.
                        Err(NoWay::CannotWalk) => stays(Some(RefuseReason::BodyPosture)),
                        Err(NoWay::Locked(_)) => stays(Some(RefuseReason::PlaceLocked)),
                        Err(NoWay::Unknown) => stays(Some(RefuseReason::PlaceNoRoad)),
                    };
                }
                MenuKind::Travel { to } => {
                    let out = self.travel(person, to);
                    minutes = i64::from(out.cost.minutes).max(1);
                    let refusal = self.why(&out.verdict);
                    result = VerbKey::new("travel").ok().map(|verb| OutcomeView {
                        verb,
                        feel: if out.done { Feel::Done } else { Feel::Refused },
                        degree: out.degree,
                        refusal,
                        issues: issues.to_vec(),
                    });
                }
                MenuKind::Wait | MenuKind::Continue => {
                    minutes = i64::from(self.cfg.scene.wait_min.max(1));
                    // A wait he chose himself has no row; one that stands for a choice he could not have does.
                    if issues.iter().any(|i| i.blocks()) {
                        result = crate::scene::wait_view(issues);
                    }
                }
                MenuKind::Link { .. } | MenuKind::Fight { .. } | MenuKind::Free { .. } => {}
            }
        }
        if let (Some(r), Some(s)) = (result, self.sessions.get_mut(&c)) {
            s.inbox.results.push(r);
        }
        if let Some(s) = self.sessions.get_mut(&c) {
            s.bound_inbox();
        }
        let minutes = if waits {
            self.begin_wait(c, minutes)
        } else {
            minutes
        };
        self.busy(person, minutes);
    }

    /// A verb of the catalog of the world, done outside a scene: the minutes it took and what its actor learns.
    fn daily_verb(
        &mut self,
        person: PersonId,
        ask: &VerbAsk<'_>,
        issues: &[IntentIssue],
    ) -> (i64, Option<OutcomeView>) {
        let run = self.run_world_verb(person, ask);
        let view = VerbKey::new(ask.verb).ok().map(|verb| OutcomeView {
            verb,
            feel: run.feel(),
            degree: run.degree,
            refusal: run.refusal,
            issues: issues.to_vec(),
        });
        (run.minutes, view)
    }

    /// Sets out for another settlement, from the menu or by a free act.
    pub(crate) fn travel(&mut self, person: PersonId, to: SiteId) -> Outcome {
        let req = we_sim::action::travel_request(person, to);
        let now = self.st.now;
        let mut exec = we_sim::ports::LocalExecutor;
        let (out, ev) = we_sim::action::run(&mut self.st, &self.or, &mut exec, &req, Some(now));
        self.log_sim(ev);
        self.emit(WorldEvent::Acted {
            person,
            verb: "travel".into(),
            done: out.done,
            minutes: out.cost.minutes,
        });
        out
    }

    /// A gesture outside a scene: the verb of the world for it. It takes no time of its own.
    fn gesture_daily(
        &mut self,
        c: ControllerId,
        person: PersonId,
        g: GestureKind,
        to: Option<ActorId>,
    ) {
        let ask = VerbAsk {
            args: Some(serde_json::json!({ "gesture": g.key() })),
            ..VerbAsk::of("gesture", to.map(TargetRef::Actor))
        };
        let run = self.run_world_verb(person, &ask);
        if let (false, Ok(verb), Some(s)) =
            (run.done, VerbKey::new("gesture"), self.sessions.get_mut(&c))
        {
            s.inbox.results.push(OutcomeView {
                verb,
                feel: run.feel(),
                degree: None,
                refusal: run.refusal,
                issues: Vec::new(),
            });
        }
    }

    /// The reason of a verdict for the actor; a code nobody has a word for is a gap and reads `World`.
    pub(crate) fn why(&mut self, v: &Verdict) -> Option<RefuseReason> {
        we_sim::action::refuse_reason(v).unwrap_or_else(|code| {
            self.gap("world.control.refusal_code", code);
            Some(RefuseReason::World)
        })
    }

    /// The content of words with the world's own ids. None = the verb, the thing or the fact is nothing
    /// anybody could act on.
    fn said_what(
        &mut self,
        c: ControllerId,
        person: PersonId,
        x: &SpeechContent,
    ) -> Option<SaidWhat> {
        let me = ActorId::Person(person);
        match x {
            SpeechContent::Ask { verb, target } => {
                let s = self.sessions.get(&c)?;
                let key = |h: Handle| s.resolve(h.0);
                let target = match target {
                    // No target named: the act is done on oneself ("quench yourself").
                    None => Target::Myself,
                    Some(EntityRef::Me) => Target::Actor(me),
                    Some(
                        EntityRef::Known(h)
                        | EntityRef::Stranger(h)
                        | EntityRef::Thing(h)
                        | EntityRef::Place(h),
                    ) => match key(*h)? {
                        HKey::Actor(a) | HKey::Unseen(a) => Target::Actor(a),
                        HKey::Item(i) => Target::Item(i),
                        HKey::Place(p) => Target::Place(p),
                        // Nobody is sent to another settlement by a word, and food in a store is no thing yet that
                        // somebody could be asked to take.
                        HKey::Site(_) | HKey::Lot { .. } | HKey::Cue(_) => return None,
                    },
                };
                if matches!(verb.as_str(), "leave" | "go") {
                    return match target {
                        Target::Place(to) => Some(SaidWhat::Ask(AskedAct::Leave { to })),
                        _ => None,
                    };
                }
                let name = serde_json::Value::String(verb.as_str().to_string());
                let action: ActionId = serde_json::from_value(name).ok()?;
                // Nobody is asked to make a speech.
                crate::scene::link_words(action)
                    .is_none()
                    .then_some(SaidWhat::Ask(AskedAct::Link { action, target }))
            }
            SpeechContent::Claim { key, value } => {
                let facts: Vec<we_contracts::keys::FactId> = self
                    .st
                    .knowledge
                    .beliefs(me, self.st.now)
                    .into_keys()
                    .collect();
                let s = self.sessions.get_mut(&c)?;
                let fact = facts.into_iter().find(|f| {
                    f.as_str() == key.as_str()
                        || crate::observe::handle_key(s, me, f.as_str()) == key.as_str()
                })?;
                let value = match value {
                    FactValue::Flag(b) => SimpleValue::flag(*b),
                    FactValue::Count(n) => SimpleValue::int(*n),
                    FactValue::Text(t) => SimpleValue::text(t.clone()),
                    _ => return None,
                };
                Some(SaidWhat::Claim(FactRef {
                    fact,
                    value,
                    topic: None,
                }))
            }
        }
    }

    /// The road of `person` to the neighbouring place `to` when he sets out at `at`, from the place
    /// whose exits his menu offers (`Engine::place_of`: the street for somebody off the graph).
    pub(crate) fn go_road(&self, person: PersonId, to: PlaceId, at: Instant) -> RoadTime {
        self.place_of(person)
            .map_or(RoadTime::Unknown, |(_, here)| {
                self.or.road_time(&self.st, person, here, to, at)
            })
    }

    /// The gaps (code, subject) of the open ground `person` crosses to the neighbouring place `to` at
    /// `at`: undecided mud or snow. A road that never leaves a building crosses none (`agents::road_outside`).
    pub(crate) fn go_ground_gaps(
        &self,
        person: PersonId,
        to: PlaceId,
        at: Instant,
    ) -> Vec<(&'static str, &'static str)> {
        match self.place_of(person) {
            Some((_, here))
                if we_sim::agents::road_outside(&self.st, &self.or, person, here, to) =>
            {
                self.or.road_ground_gaps(&self.st, person, at)
            }
            _ => Vec::new(),
        }
    }

    /// How fast `person` walks the road to the neighbouring place `to` when he sets out at `at`, m/s: the
    /// pace the minutes of `go_road` are read from, under the open sky when the road crosses open ground,
    /// else on the floors of the building, and slower where he wades. None = his speed is unknown.
    pub(crate) fn go_pace(&self, person: PersonId, to: PlaceId, at: Instant) -> Option<f64> {
        let (_, here) = self.place_of(person)?;
        let pace = we_sim::oracles::WalkPace::of(&self.st, &self.or, person, at)?;
        let open = we_sim::agents::road_outside(&self.st, &self.or, person, here, to);
        let dry = if open {
            pace.outdoors_ms
        } else {
            pace.indoors_ms
        };
        let site = self.st.people.get(person)?.core.site;
        let env = we_sim::sky::outside_body_env(&self.st, &self.or, site, at);
        let wade = we_sim::flood::wading(&self.st, &self.or, person, at, &env)?;
        Some(
            [here, to]
                .iter()
                .filter_map(|p| wade.get(p).copied())
                .fold(dry, f64::min),
        )
    }

    /// \[NEW\] Whether he takes the way for barred by a locked door, by what he knows now.
    pub(crate) fn thinks_barred(&self, person: PersonId, here: PlaceId, to: PlaceId) -> bool {
        we_sim::known::thinks_barred(&self.st, &self.or, person, here, to, self.st.now)
    }

    /// Whole minutes of the road of `person` to the neighbouring place `to` at `at`, or why he does not set out, by what
    /// he knows.
    pub(crate) fn way_minutes(
        &mut self,
        person: PersonId,
        to: PlaceId,
        at: Instant,
    ) -> Result<i64, NoWay> {
        match self.go_road(person, to, at) {
            RoadTime::CannotWalk => Err(NoWay::CannotWalk),
            RoadTime::Unknown => {
                self.gap(GO_ROAD_GAP, GO_ROAD_ABOUT);
                Err(NoWay::Unknown)
            }
            RoadTime::Minutes(m) => {
                let here = self.place_of(person).map(|(_, here)| here);
                if here.is_some_and(|here| self.thinks_barred(person, here, to)) {
                    Err(NoWay::Locked(0))
                } else {
                    Ok((m.ceil() as i64).max(1))
                }
            }
        }
    }

    /// The one timed move of a person of this crate: a walk from the menu, leaving a scene, leaving for a
    /// shift. He sets out at `at`, the effort is logged, he arrives and is free at the end of the road, and the
    /// arrival counts for his work. The time on the road is no off-screen rest (DECISIONS.md 35). A door that is locked and
    /// that he did not know of stops him before it.
    pub(crate) fn set_out(
        &mut self,
        person: PersonId,
        to: PlaceId,
        at: Instant,
    ) -> Result<i64, NoWay> {
        let minutes = self.way_minutes(person, to, at)?;
        let here = self.place_of(person).map(|(_, here)| here);
        let shut = here.and_then(|h| we_sim::known::shut_on(&self.st, &self.or, person, h, to));
        let (to, minutes) = match &shut {
            Some(s) => (s.before, s.minutes(minutes)),
            None => (to, minutes),
        };
        if let Some(s) = &shut {
            let tried = at.saturating_add(Span::minutes(minutes));
            we_sim::known::comes_to(&mut self.st, person, s, tried);
            if minutes == 0 {
                return Err(NoWay::Locked(0));
            }
        }
        for (code, about) in self.go_ground_gaps(person, to, at) {
            self.gap(code, about);
        }
        let pace = self.go_pace(person, to, at);
        let who = ActorId::Person(person);
        let spent = Span::minutes(minutes);
        // One batch: the effort covers the minutes of the time effect beside it.
        let mut fx = Vec::new();
        match walk_effort(minutes, pace) {
            Some(delta) => fx.push(Effect::Need {
                who: person,
                need: NeedKey::Fatigue,
                delta,
            }),
            None => self.gap(
                "world.control.walk",
                format!("{person:?}: no effort for {minutes} min at {pace:?} m/s"),
            ),
        }
        fx.push(Effect::Time { who, spent });
        fx.push(Effect::Move {
            who,
            to: Location {
                place: to,
                pos: None,
            },
        });
        let end = at.saturating_add(spent);
        match we_sim::apply_effects(&mut self.st, &self.or, &fx, None, end) {
            Ok(ev) => self.log_sim(ev),
            Err(e) => {
                self.gap("world.control.walk", e.to_string());
                return Err(NoWay::Unknown);
            }
        }
        let old = self.st.people.get(person).map(|p| p.plan.busy_until);
        if let Some(p) = self.st.people.get_mut(person) {
            p.plan.busy_until = at.minute().0.saturating_add(minutes);
        }
        self.st.schedule_wake(person, old);
        shut.map_or(Ok(minutes), |_| Err(NoWay::Locked(minutes)))
    }
}

/// The effort of a walk of `minutes` at `pace_m_s`: MET x 10 x minutes, as the world verbs report it (w1
/// 3.10). None = the pace is unknown or no walk.
fn walk_effort(minutes: i64, pace_m_s: Option<f64>) -> Option<i32> {
    let met = pace_m_s.and_then(we_acts::walk_met)?;
    let effort = minutes.checked_mul((met * 10.0).round() as i64)?;
    i32::try_from(effort).ok()
}
