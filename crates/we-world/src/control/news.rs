//! What the events of the world tell the persons who are driven by a controller.

use super::*;
use we_contracts::effect::{Effect, Party};
use we_mind::events::MindEvent;
use we_mind::person::work::WorkEvent;

impl<S: EventStore> Engine<S> {
    /// Notes the events for the sessions they concern. Called for live events and for those of a replay
    /// alike: the news are part of the session.
    pub(crate) fn note_news<'a>(&mut self, evs: impl Iterator<Item = (Instant, &'a SimEvent)>) {
        if self.sessions.is_empty() {
            return;
        }
        let mut told: Vec<(ControllerId, Instant, NewsKind)> = Vec::new();
        for (at, ev) in evs {
            for (whom, what) in news_of(&self.st, ev) {
                for (c, s) in self.sessions.iter().filter(|(_, s)| !s.died) {
                    let his = match whom {
                        Whom::One(p) => p == s.person,
                        Whom::Site(x) => self
                            .st
                            .people
                            .get(s.person)
                            .is_some_and(|p| p.core.site == x),
                    };
                    if his {
                        told.push((*c, at, what.clone()));
                    }
                }
            }
        }
        for (c, at, what) in told {
            if let Some(s) = self.sessions.get_mut(&c) {
                s.tell(at, what);
            }
        }
    }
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
        SimEvent::Drafted { who, .. } => one(who, NewsKind::Drafted),
        SimEvent::Enlisted { who, rank, .. } => one(who, NewsKind::Enlisted { rank: rank.view() }),
        _ => Vec::new(),
    }
}
