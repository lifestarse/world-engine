//! \[NEW\] What the handler of a verb answers before anything is done. The judge asks it before the act has a number and
//! before anybody sets out, and who then does the act does what it said: there is no second opinion. Of his body, his purse,
//! his things and what is before him it knows how they are; of a door he does not stand before and of a healer he does not
//! see, what he knows himself (`known`). The rest he learns on the spot.

use super::*;

/// Who asks for what, and what the judge found.
pub(super) struct Asked<'a> {
    pub pid: PersonId,
    pub req: &'a ActionRequest,
    pub entry: &'static CatalogEntry,
    pub judged: &'a Judged,
    /// Where he walks before he begins.
    pub to: Option<PlaceId>,
    /// Where he does it: there, or where he stands.
    pub there: Option<PlaceId>,
}

impl<'a> Asked<'a> {
    pub fn of(
        st: &WorldState,
        or: &WorldOracles,
        pid: PersonId,
        req: &'a ActionRequest,
        entry: &'static CatalogEntry,
        judged: &'a Judged,
    ) -> Asked<'a> {
        let to = walks_to(st, or, pid, req, judged.start);
        Asked {
            pid,
            req,
            entry,
            judged,
            to,
            there: to.or_else(|| crate::agents::where_at(st, pid, judged.start)),
        }
    }

    /// Whom it is about.
    pub fn target(&self) -> Option<PersonId> {
        person_of(self.req.target.as_ref().and_then(|t| t.actor()))
    }
}

/// The answer of a handler.
pub(super) enum Answer {
    /// The whole of the act, or why it comes to nothing: there is only to do so.
    Whole(Done),
    /// Nothing speaks against it; what comes of it the doing shows: a walk, a search, hands on a body.
    Open,
}

impl Answer {
    /// Nothing speaks against it, or why it cannot be done.
    fn open(may: Result<(), &'static str>) -> Answer {
        may.map_or_else(|why| Answer::Whole(Done::fail(why)), |()| Answer::Open)
    }

    /// The verdict by which he does not begin it. That somebody else says no is no such reason: he asks and is refused; and
    /// an error of the engine is reported with the act.
    pub fn refusal(&self, verb: &VerbKey) -> Option<Verdict> {
        let Answer::Whole(d) = self else {
            return None;
        };
        if d.ok || d.error.is_some() {
            return None;
        }
        let no = handler_refusal(verb, d.reason.clone());
        let others = refuse_reason(&no) == Ok(Some(RefuseReason::OtherRefused));
        (!others).then_some(no)
    }
}

/// What the handler of `a` answers, with nothing changed. `look`: the roll of the act; before it nobody knows how well he
/// does it, only that he can.
pub(super) fn answer(
    st: &WorldState,
    or: &WorldOracles,
    exec: &dyn ActExecutor,
    a: &Asked<'_>,
    look: Option<&CheckResult>,
) -> Answer {
    let (pid, req, start) = (a.pid, a.req, a.judged.start);
    // The healer opens his door to who comes for care.
    let to = a.to.filter(|_| a.entry.handler != Handler::SeekCare);
    let here = to.and_then(|_| crate::agents::where_at(st, pid, start));
    let barred = |(to, here)| crate::known::thinks_barred(st, or, pid, here, to, start);
    if to.zip(here).is_some_and(barred) {
        return Answer::open(Err("door.locked"));
    }
    Answer::Whole(match a.entry.handler {
        Handler::None => Done::ok(Vec::new(), Span::ZERO),
        Handler::Wait => match arg(req, "minutes").and_then(|v| v.as_i64()) {
            Some(m) if (0..=i64::from(u32::MAX)).contains(&m) => {
                Done::ok(Vec::new(), Span::minutes(m))
            }
            _ => Done::fail("args.minutes"),
        },
        Handler::Travel => {
            let way = a.judged.way.map(drop);
            return Answer::open(way.ok_or("place.unknown"));
        }
        Handler::GoPlace => {
            return Answer::open(match &req.target {
                Some(TargetRef::Place(to)) => can_go(st, or, pid, req, *to, start),
                _ => Err("no_such_place"),
            })
        }
        Handler::Flee => {
            let stands = crate::agents::where_at(st, pid, start);
            let way = stands.and_then(|_| flee_target(st, or, pid, start));
            return Answer::open(way.map(drop).ok_or("flee.nowhere"));
        }
        Handler::Meet => match a.target() {
            Some(t) if !st.people.get(t).is_some_and(|p| p.core.alive) => Done::fail("no_such"),
            Some(t) if !same_town(st, pid, t) => Done::fail("not_here"),
            Some(t) => Done::ok(
                vec![
                    Effect::Known { who: pid, whom: t },
                    Effect::Known { who: t, whom: pid },
                ],
                Span::minutes(1),
            ),
            None => Done::fail("no_such"),
        },
        Handler::Household => household(st, or, a, look),
        Handler::Exchange(deal) => {
            let d = exchange(st, or, pid, a.target(), req, deal, start);
            lacks(st, pid, &d.effects).unwrap_or(d)
        }
        Handler::ContestAfter => return Answer::Open,
        Handler::SeekCare => {
            let no_healer = crate::care::NoCare::NoHealer.code();
            let may = a.target().ok_or(no_healer);
            return Answer::open(
                may.and_then(|h| crate::care::can_seek(st, or, pid, h, a.there, start)),
            );
        }
        Handler::Port(..) if a.entry.verb == PRESS => {
            let on = a.target().unwrap_or(pid);
            return Answer::open(crate::care::can_press(st, pid, on, start).map(drop));
        }
        Handler::Port(port, fixed) => {
            let call = PortCall {
                req,
                entry: a.entry,
                port,
                fixed,
                degree: None,
                start,
            };
            // An engine above that does not say beforehand what it does is asked by doing.
            let Some(r) = exec.plan(st, or, &call) else {
                return Answer::Open;
            };
            if !r.ok {
                return Answer::Whole(Done {
                    reason: r.reason,
                    ..Done::fail("failed")
                });
            }
            if let Some(no) = lacks(st, pid, &r.effects) {
                return Answer::Whole(no);
            }
            let own = a.entry.duration_key.filter(|_| r.time.is_none());
            let s = own.and_then(|key| person_seconds(st, or, pid, req, key, start));
            let never = s.is_some_and(|s| Span::from_seconds_f64(s).is_err());
            return Answer::open(if never {
                Err("body.impossible")
            } else {
                Ok(())
            });
        }
    })
}

/// He has not got what he would give: he knows his own purse. That of the other he learns when he asks.
fn lacks(st: &WorldState, pid: PersonId, effects: &[Effect]) -> Option<Done> {
    let short = doing::can_pay(st, effects, Some(pid)).err();
    short.map(|e| match shortage_of(&e) {
        Some(code) => Done::fail(code.code()),
        None => Done::error("effects.refused", &e),
    })
}
