//! What the events of the world tell the persons who are driven by a controller.

use super::*;
use crate::scene::HeardRaw;
use we_contracts::control::{FeltItem, HeardItem};
use we_contracts::effect::{Effect, Party};
use we_contracts::keys::TopicKey;
use we_contracts::scales::{FeltKind, HearLevel, SoundKind, SpeechAct, Understand};
use we_mind::events::MindEvent;
use we_mind::person::work::WorkEvent;

impl<S: EventStore> Engine<S> {
    /// Notes the events for the sessions they concern. Called for live events and for those of a replay
    /// alike: the news are part of the session.
    pub(crate) fn note_news<'a>(&mut self, evs: impl Iterator<Item = (Instant, &'a SimEvent)>) {
        if self.sessions.is_empty() {
            return;
        }
        let mut told: Vec<(PersonId, Instant, Concern)> = Vec::new();
        for (at, ev) in evs {
            let mut news = news_of(&self.st, ev);
            for s in self.sessions.values_mut().filter(|s| !s.died) {
                let me = s.person;
                news.extend(hazard_known(&self.st, me, ev).map(|k| (Whom::One(me), k)));
                news.extend(faint_row(s, ev).map(|k| (Whom::One(me), k)));
            }
            for (whom, what) in news {
                for s in self.sessions.values().filter(|s| !s.died) {
                    let his = match whom {
                        Whom::One(p) => p == s.person,
                        Whom::Site(x) => self
                            .st
                            .people
                            .get(s.person)
                            .is_some_and(|p| p.core.site == x),
                    };
                    if his {
                        told.push((s.person, at, Concern::News(what.clone())));
                    }
                }
            }
            told.extend(self.called(ev).map(|(p, c)| (p, at, c)));
            told.extend(
                self.done_beside(ev, at)
                    .into_iter()
                    .map(|(p, c)| (p, at, c)),
            );
        }
        for (pid, at, c) in told {
            self.concerns(pid, at, c);
        }
    }

    /// \[NEW\] The one way by which anything that concerns a person reaches his controller: the row is kept for his next look,
    /// and what he does is broken off when it is a thing to be asked about now. A sleeper and a senseless one keep the row
    /// and are not woken by it.
    pub(crate) fn concerns(&mut self, pid: PersonId, at: Instant, c: Concern) {
        let id = self
            .sessions
            .values()
            .find(|s| s.person == pid && !s.died)
            .map(|s| s.controller);
        let Some(mut s) = id.and_then(|c| self.sessions.remove(&c)) else {
            return;
        };
        let ends = match c.breaks() {
            Breaks::Act => true,
            Breaks::Wait => s.waiting,
            Breaks::Nothing => false,
        };
        match c {
            Concern::News(k) => s.tell(at, k),
            Concern::Heard(h) => s.inbox.heard.push(h),
            // A hand on him tells who it is.
            Concern::Felt { kind, by } => {
                let from = by.map(|a| self.actor_ref(&mut s, pid, a).0);
                s.inbox.felt.push(FeltItem {
                    kind,
                    from,
                    part: None,
                    strength: None,
                    bearing: None,
                });
            }
        }
        s.bound_inbox();
        let his_own = !s.by_npc();
        self.sessions.insert(s.controller, s);
        let awake = self
            .st
            .people
            .get(pid)
            .and_then(|p| p.body.as_ref())
            .is_none_or(|b| b.vit.conscious() && !b.asleep());
        if ends && awake && his_own {
            self.free_now(pid);
        }
    }

    /// \[NEW\] He is asked now and not at the end of what he does. Who is held by a scene is asked by the scene, and nobody
    /// stops in the middle of a road between two settlements.
    pub(crate) fn free_now(&mut self, pid: PersonId) {
        for s in self
            .sessions
            .values_mut()
            .filter(|s| s.person == pid && !s.by_npc())
        {
            s.waiting = false;
            s.tending = None;
        }
        let now = self.st.now.minute().0;
        let Some(p) = self.st.people.get_mut(pid).filter(|p| {
            p.core.alive && p.scene_held.is_none() && !p.on_road() && p.plan.busy_until > now
        }) else {
            return;
        };
        let old = std::mem::replace(&mut p.plan.busy_until, now);
        self.st.schedule_wake(pid, Some(old));
    }

    /// \[NEW\] What somebody did to a person or said beside him: who is touched feels it, who is talked to and who stands by
    /// hears a voice. The words of such a talk are not known.
    fn done_beside(&self, ev: &SimEvent, at: Instant) -> Vec<(PersonId, Concern)> {
        use we_perception::senses::sound;
        let SimEvent::Action {
            actor: ActorId::Person(who),
            verb,
            target: Some(TargetRef::Actor(ActorId::Person(him))),
            done: true,
            ..
        } = ev
        else {
            return Vec::new();
        };
        let mine = |p: PersonId| self.sessions.values().any(|s| s.person == p && !s.died);
        if who == him {
            return Vec::new();
        }
        let by = ActorId::Person(*who);
        if let Some(kind) = touch_of(verb.as_str()).filter(|_| mine(*him)) {
            return vec![(*him, Concern::Felt { kind, by: Some(by) })];
        }
        if !matches!(verb.as_str(), "talk" | "meet") {
            return Vec::new();
        }
        let Some(here) = we_sim::agents::where_at(&self.st, *who, at) else {
            return Vec::new();
        };
        let voice = sound::voice_db(Volume::Normal);
        self.sessions
            .values()
            .filter(|s| !s.died && s.person != *who)
            .filter(|s| {
                self.st
                    .people
                    .get(s.person)
                    .is_some_and(|p| p.scene_held.is_none())
                    && we_sim::agents::where_at(&self.st, s.person, at) == Some(here)
            })
            .filter_map(|s| {
                let v = we_sim::senses::view_of(&self.st, &self.or, s.person, here, at)?;
                if we_sim::senses::hears(&v, voice, true) < HearLevel::Voice {
                    return None;
                }
                let item = crate::scene::speech_item(
                    HearLevel::Voice,
                    Understand::None,
                    None,
                    SpeechAct::Statement,
                    Volume::Normal,
                    false,
                    None,
                );
                let raw = HeardRaw {
                    from: Some(by),
                    // He is spoken to, whatever was said.
                    item: HeardItem {
                        to_me: s.person == *him,
                        ..item
                    },
                    at,
                };
                Some((s.person, Concern::Heard(raw)))
            })
            .collect()
    }

    /// \[NEW\] A call for him, and the pains of a birth.
    fn called(&self, ev: &SimEvent) -> Option<(PersonId, Concern)> {
        use we_sim::care::Call;
        match ev {
            SimEvent::Called {
                who, by, what, at, ..
            } => {
                let text = match what {
                    Call::Wound => "I am hurt, help me!",
                    Call::Labour => "The child is coming, help me!",
                    Call::Help => "Please help me.",
                };
                let age_y = self.speech_age(*by);
                let text = crate::stage::line_of_age(SpeechAct::Request, text, age_y);
                let item = HeardItem {
                    sound: Some(SoundKind::Cry),
                    ..crate::scene::speech_item(
                        HearLevel::Words,
                        Understand::Full,
                        Some(text),
                        SpeechAct::Request,
                        Volume::Shout,
                        true,
                        None,
                    )
                };
                let raw = HeardRaw {
                    from: Some(ActorId::Person(*by)),
                    item,
                    at: *at,
                };
                Some((*who, Concern::Heard(raw)))
            }
            SimEvent::Labour { who, .. } => Some((
                *who,
                Concern::Felt {
                    kind: FeltKind::Other,
                    by: None,
                },
            )),
            _ => None,
        }
    }

    /// \[NEW\] Where each person who decides for himself stands outside a scene, and who is there with him.
    pub(crate) fn company(&self) -> Vec<Beside> {
        self.sessions
            .values()
            .filter(|s| !s.by_npc() && !s.died)
            .filter(|s| {
                self.st
                    .people
                    .get(s.person)
                    .is_some_and(|p| p.core.alive && p.scene_held.is_none() && !p.on_road())
            })
            .filter_map(|s| {
                let here = self.here_now(s.person)?;
                Some(Beside {
                    of: s.controller,
                    here,
                    who: self.who_is_at(here).into_iter().collect(),
                })
            })
            .collect()
    }

    /// \[NEW\] Who came to and who went from the place of each since `company`: he is told of those he notices, in a room of
    /// everybody, in the open of those he knows.
    pub(crate) fn comings(&mut self, before: Vec<Beside>) {
        let now = self.st.now;
        for b in before {
            let Some(me) = self.sessions.get(&b.of).map(|s| s.person) else {
                continue;
            };
            let held = |p: &we_sim::Person| !p.core.alive || p.scene_held.is_some();
            if self.st.people.get(me).is_none_or(held) || self.here_now(me) != Some(b.here) {
                continue;
            }
            let there: BTreeSet<PersonId> = self.who_is_at(b.here).into_iter().collect();
            if there == b.who {
                continue;
            }
            let Some(mut s) = self.sessions.remove(&b.of) else {
                continue;
            };
            let mut rows = Vec::new();
            if let Some(v) = we_sim::senses::view_of(&self.st, &self.or, me, b.here, now) {
                let lux = v.light(&self.st, &self.or);
                let room = self.graphs.get(&v.site).is_some_and(|g| g.indoors(b.here));
                for o in there.symmetric_difference(&b.who).copied() {
                    let hides = self.st.hidden_from(ActorId::Person(o), ActorId::Person(me));
                    if o == me || hides || !self.st.people.get(o).is_some_and(|p| p.core.alive) {
                        continue;
                    }
                    let how = we_sim::senses::notice(&self.st, &self.or, &v, lux, o, false);
                    if !how.any() || !(room || we_sim::acquaintance::knows(&self.st, me, o)) {
                        continue;
                    }
                    let who = self.noticed_ref(&mut s, me, o, how).0;
                    rows.push(if there.contains(&o) {
                        NewsKind::Came { who }
                    } else {
                        NewsKind::Left { who }
                    });
                }
            }
            self.sessions.insert(b.of, s);
            for k in rows {
                self.concerns(me, now, Concern::News(k));
            }
        }
    }

    /// \[NEW\] Who fell senseless is remembered with the instant, and who came to is told how long he was gone.
    pub(crate) fn note_faints(&mut self) {
        let now = self.st.now;
        let mut back = Vec::new();
        for s in self.sessions.values_mut().filter(|s| !s.died) {
            let Some(b) = self
                .st
                .people
                .get(s.person)
                .filter(|p| p.core.alive)
                .and_then(|p| p.body.as_ref())
            else {
                continue;
            };
            if !b.vit.conscious() {
                let gone = Span::seconds(b.vit.unconscious_s.max(0.0) as i64);
                s.fainted_at.get_or_insert(now - gone);
            } else if let Some(from) = s.fainted_at.take() {
                back.push((s.person, fainted(from, now)));
            }
        }
        for (pid, k) in back {
            self.concerns(pid, now, Concern::News(k));
        }
    }
}

/// \[NEW\] Something that concerns a person who has a controller.
pub(crate) enum Concern {
    News(NewsKind),
    Heard(HeardRaw),
    Felt { kind: FeltKind, by: Option<ActorId> },
}

/// \[NEW\] What a concern breaks off.
enum Breaks {
    Nothing,
    /// He only waits: he is asked now. An act of work goes on.
    Wait,
    /// Nobody goes on with what he does.
    Act,
}

impl Concern {
    fn breaks(&self) -> Breaks {
        match self {
            Concern::News(
                NewsKind::Arrested { .. }
                | NewsKind::OutOfFire
                | NewsKind::HomeLost { .. }
                | NewsKind::Fainted { .. }
                | NewsKind::Hazard { seen: true, .. },
            ) => Breaks::Act,
            Concern::News(NewsKind::Left { .. }) => Breaks::Nothing,
            Concern::News(_) => Breaks::Wait,
            // Somebody in need calls him.
            Concern::Heard(h) if h.item.sound == Some(SoundKind::Cry) => Breaks::Act,
            Concern::Heard(h) if h.item.to_me => Breaks::Wait,
            Concern::Heard(_) => Breaks::Nothing,
            Concern::Felt { kind, .. } => match kind {
                FeltKind::Grab | FeltKind::Push | FeltKind::Hit | FeltKind::Other => Breaks::Act,
                _ => Breaks::Wait,
            },
        }
    }
}

/// \[NEW\] A person who decides for himself, his place and who was there.
pub(crate) struct Beside {
    of: ControllerId,
    here: PlaceId,
    who: BTreeSet<PersonId>,
}

/// \[NEW\] What the skin feels of a verb somebody does to one.
fn touch_of(verb: &str) -> Option<FeltKind> {
    use we_sim::action::Handler;
    if verb == "wrestle" {
        return Some(FeltKind::Grab);
    }
    match we_sim::action::entry(verb)?.handler {
        Handler::Port("fight.resolve", "grab" | "hold" | "drag") => Some(FeltKind::Grab),
        Handler::Port("fight.resolve", "push") => Some(FeltKind::Push),
        Handler::Port("fight.strike", _) => Some(FeltKind::Hit),
        Handler::Port("aid", _) => Some(FeltKind::Touch),
        _ => None,
    }
}

fn fainted(from: Instant, to: Instant) -> NewsKind {
    let gone = to.since(from).as_minutes_floor().max(1);
    NewsKind::Fainted {
        minutes: u32::try_from(gone).unwrap_or(u32::MAX),
    }
}

/// \[NEW\] A faint of his that began and ended within one step of the body.
fn faint_row(s: &mut Session, ev: &SimEvent) -> Option<NewsKind> {
    let SimEvent::Body { who, at, kind, .. } = ev else {
        return None;
    };
    if *who != ActorId::Person(s.person) {
        return None;
    }
    match kind.as_str() {
        "faint" => {
            s.fainted_at.get_or_insert(*at);
            None
        }
        "woke" => s.fainted_at.take().map(|from| fainted(from, *at)),
        _ => None,
    }
}

/// \[NEW\] A hazard his site was told of, as he knows it; None = it did not reach him.
fn hazard_known(st: &we_sim::WorldState, me: PersonId, ev: &SimEvent) -> Option<NewsKind> {
    use we_contracts::scales::{Band3, MemorySource};
    use we_perception::knowledge::Value;
    let SimEvent::HazardTold { fact, .. } = ev else {
        return None;
    };
    let b = st.knowledge.belief(ActorId::Person(me), fact, st.now)?;
    let strength = match &b.value {
        Value::Map(m) => match m.get("strength") {
            Some(Value::Str(x)) => match x.as_str() {
                "weak" | "small" => Some(Band3::Low),
                "strong" => Some(Band3::Mid),
                "terrible" | "large" => Some(Band3::High),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    // "hazard.<kind>.<where>.<when>" (`we_sim::wide::tell`).
    let kind = fact.as_str().split('.').nth(1)?;
    Some(NewsKind::Hazard {
        key: TopicKey::new(format!("hazard.{kind}")).ok()?,
        strength,
        seen: b.source != MemorySource::Heard,
    })
}

/// Whom an event concerns.
#[derive(Copy, Clone)]
enum Whom {
    One(PersonId),
    /// Everybody who lives in the site.
    Site(SiteId),
}

/// The news an event is, and for whom. An event nobody has to be told gives none.
fn news_of(st: &we_sim::WorldState, ev: &SimEvent) -> Vec<(Whom, NewsKind)> {
    let one = |who: &PersonId, what: NewsKind| vec![(Whom::One(*who), what)];
    match ev {
        SimEvent::Mind(MindEvent::WorkIncident(i)) => match &i.event {
            WorkEvent::Late { who, minutes, .. } => {
                one(who, NewsKind::WorkLate { minutes: *minutes })
            }
            WorkEvent::Absent { who, minutes, .. } => {
                one(who, NewsKind::WorkAbsent { minutes: *minutes })
            }
            WorkEvent::Deduction {
                amount,
                effect:
                    Effect::Money {
                        from: Party::Person(who),
                        ..
                    },
            } => one(who, NewsKind::WorkFined { amount: amount.0 }),
            WorkEvent::Warning { who, strikes } => {
                one(who, NewsKind::WorkWarned { strikes: *strikes })
            }
            WorkEvent::Fired { who } => one(who, NewsKind::WorkFired),
            // The displeasure is in the mind of the boss.
            WorkEvent::Deduction { .. } | WorkEvent::Displeasure { .. } => Vec::new(),
        },
        SimEvent::FineUnpaid { who, amount, .. } => {
            one(who, NewsKind::WorkOwed { amount: amount.0 })
        }
        SimEvent::Law { case, step } => {
            let Some(c) = st.society.cases.iter().find(|c| c.n == *case) else {
                return Vec::new();
            };
            let who = &c.raw.actor;
            if step == "guard" && c.held {
                one(
                    who,
                    NewsKind::Arrested {
                        offence: c.raw.kind,
                    },
                )
            } else if let (true, Some(x)) = (step.starts_with("sentence:"), c.sentence.as_ref()) {
                one(who, NewsKind::Sentenced { sentence: x.view() })
            } else if step == "released" {
                one(who, NewsKind::Released)
            } else {
                Vec::new()
            }
        }
        SimEvent::WarDeclared { site, .. } => vec![(Whom::Site(*site), NewsKind::WarDeclared)],
        SimEvent::WarEnded { site, .. } => vec![(Whom::Site(*site), NewsKind::WarEnded)],
        SimEvent::OutOfFire { who, .. } => one(who, NewsKind::OutOfFire),
        SimEvent::Displaced { who, cause } => TopicKey::new(format!("hazard.{cause}"))
            .map(|cause| one(who, NewsKind::HomeLost { cause }))
            .unwrap_or_default(),
        SimEvent::Drafted { who, .. } => one(who, NewsKind::Drafted),
        SimEvent::Enlisted { who, rank, .. } => one(who, NewsKind::Enlisted { rank: rank.view() }),
        _ => Vec::new(),
    }
}
