//! \[NEW\] What people are at. A daily act is lived minute by minute: what it gives and what it costs comes with the time
//! he was at it, so who is called away has the share of the minutes he lived and no more, and so has whom he talked with.
//!
//! An act that somebody begins in the course of the day (`agents::go_and_act`) is kept here from its start (`begin`) until
//! it is over or he leaves off (`settle`), in the order of these instants. What can be handed over only once, a purchase,
//! rent, a wound that is bound, comes with the last minute or not at all. `action::run` by itself lives the whole act at once.
use super::*;
use crate::larder::Plate;
use serde::Serialize;

/// How much of an act was lived, ms.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Lived {
    done: i64,
    whole: i64,
}

impl Lived {
    pub const WHOLE: Lived = Lived { done: 1, whole: 1 };

    fn of_time(lived: Span, whole: Span) -> Lived {
        let whole = whole.0.max(1);
        Lived {
            done: lived.0.clamp(0, whole),
            whole,
        }
    }
    pub fn is_whole(self) -> bool {
        self.done == self.whole
    }
    pub fn nothing(self) -> bool {
        self.done == 0
    }
    /// What so much gives by then: whole points alone, nothing for a part of one.
    pub fn of(self, n: i64) -> i64 {
        (i128::from(n) * i128::from(self.done) / i128::from(self.whole)) as i64
    }
    /// What so much costs by then: who takes a part of a coin's worth pays the coin.
    fn cost(self, n: i64) -> i64 {
        n - Lived {
            done: self.whole - self.done,
            whole: self.whole,
        }
        .of(n)
    }
    pub fn share(self) -> f64 {
        self.done as f64 / self.whole as f64
    }
    /// How far a need counted from the minute `from` is met: wholly, and it counts from `to`.
    pub fn toward(self, from: i64, to: i64) -> i64 {
        if self.is_whole() || to < from {
            to
        } else {
            from + self.of(to - from)
        }
    }
}

/// An act somebody is at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Doing {
    who: PersonId,
    verb: VerbKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    with: Option<PersonId>,
    start: Instant,
    end: Instant,
    /// When he leaves off: the end, or the instant something broke it off.
    till: Instant,
    /// What the whole of it gives and takes.
    effects: Vec<Effect>,
    posts: Vec<Post>,
    /// The food before him.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plates: Vec<Plate>,
    /// The effort of the whole, met10 x minutes, and its minutes: the body lives them as they come (`PlanExt::met_min`).
    met_min: i64,
    cover_min: i64,
}

/// Everybody's, in the order they leave off.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Doings(Vec<Doing>);

impl Doings {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// The cookings that go on, and when each is done: what will be laid into a larder then is known before.
    pub fn cookings(&self) -> impl Iterator<Item = (Instant, &Effect)> {
        let going = self.0.iter().filter(|d| d.till == d.end);
        going.flat_map(|d| {
            let cook = d
                .effects
                .iter()
                .filter(|e| matches!(e, Effect::Cook { .. }));
            cook.map(|e| (d.end, e))
        })
    }
    /// Whom `h` dresses for having come to him (`care::seek`), from when and until when, the first not over at `at`: in
    /// that time his hands are at nothing else.
    pub(crate) fn in_hand(&self, h: PersonId, at: Instant) -> Option<(PersonId, Instant, Instant)> {
        let his = |d: &&Doing| d.with == Some(h) && d.verb.as_str() == SEEK_CARE && d.till > at;
        let first = self.0.iter().filter(his).min_by_key(|d| d.start)?;
        Some((first.who, first.start, first.till))
    }
    fn works(&self, who: PersonId, at: Instant) -> bool {
        let work = |d: &Doing| d.verb.as_str() == verbs::verb::WORK && d.till > at;
        self.0.iter().any(|d| d.who == who && work(d))
    }
    fn put(&mut self, d: Doing) {
        let key = (d.till, d.who);
        let i = self.0.partition_point(|x| (x.till, x.who) < key);
        self.0.insert(i, d);
    }
    fn due(&mut self, by: Instant) -> Option<Doing> {
        (self.0.first()?.till <= by).then(|| self.0.remove(0))
    }
    /// Takes out what `who` is at.
    fn take(&mut self, who: PersonId) -> Option<Doing> {
        let i = self.0.iter().position(|d| d.who == who)?;
        Some(self.0.remove(i))
    }
    /// Gives what he was at, as it was before, and how much of it he does not live.
    fn cut(&mut self, who: PersonId, at: Instant) -> Option<(VerbKey, Option<PersonId>, Span)> {
        if !self.0.iter().any(|d| d.who == who && d.till > at) {
            return None;
        }
        let mut d = self.take(who)?;
        let till = at.max(d.start);
        let was = (d.verb.clone(), d.with, d.till.since(till));
        d.till = till;
        self.put(d);
        Some(was)
    }
    /// The same minutes at another verb.
    #[cfg(test)]
    pub(crate) fn rename(&mut self, who: PersonId, verb: &str) {
        for d in self.0.iter_mut().filter(|d| d.who == who) {
            d.verb = we_mind::person::verbs::vkey(verb);
        }
    }
    /// The food of the plates as matter, kg.
    #[cfg(test)]
    pub(crate) fn food_kg(&self) -> f64 {
        let plates = self.0.iter().flat_map(|d| &d.plates);
        plates.map(Plate::kg).sum()
    }
}

/// What came of an act that is over.
pub(crate) struct Settled {
    /// Whose act it was; only the tests ask.
    #[allow(dead_code)]
    pub who: PersonId,
    pub at: Instant,
    pub events: Vec<SimEvent>,
}

impl WorldState {
    /// Something breaks off what `who` is at; he has what he lived of it.
    pub(crate) fn break_off(&mut self, who: PersonId, at: Instant) {
        let Some((verb, with, lost)) = self.doings.cut(who, at) else {
            return;
        };
        match (verb.as_str(), with) {
            (SEEK_CARE, Some(healer)) => self.hands_free(healer, at),
            (crate::burial::BURY, Some(dead)) => crate::burial::left_off(self, dead, lost),
            _ => {}
        }
    }

    /// `who` goes away, falls asleep or senseless at `at`: whoever talks with him or is dressed by him stands alone and
    /// turns to something else.
    pub(crate) fn left_alone(&mut self, who: PersonId, at: Instant) {
        self.left_by(who, &[verbs::verb::TALK, SEEK_CARE], at);
    }

    /// The healer `who` lets go of whom he dresses; who is still on his way to him comes all the same.
    pub(crate) fn lets_go(&mut self, who: PersonId, at: Instant) {
        if (self.doings.in_hand(who, at)).is_some_and(|(_, from, _)| from <= at) {
            self.left_by(who, &[SEEK_CARE], at);
        }
    }

    fn left_by(&mut self, who: PersonId, verbs: &[&str], at: Instant) {
        let with_him: Vec<PersonId> = (self.doings.0.iter())
            .filter(|d| d.with == Some(who) && verbs.contains(&d.verb.as_str()) && d.till > at)
            .map(|d| d.who)
            .collect();
        for t in with_him {
            self.doings.cut(t, at);
            self.turn_anew(t, at);
        }
    }

    /// He is free from `at` on, and is asked then what he does.
    fn turn_anew(&mut self, who: PersonId, at: Instant) {
        self.free_from(who, at);
        if (self.people.get(who)).is_some_and(|p| p.control == ControlKind::Npc) {
            self.fallen.push((who, at));
        }
    }

    /// The healer begins to dress somebody at `at`, or whom he dressed is gone: he has left what he was at. Who is at work
    /// is at it with the wounded too; who is on a road or in a scene has his own time.
    fn hands_free(&mut self, healer: PersonId, at: Instant) {
        let elsewhere = gone(self, healer).is_some_and(|t| t <= at);
        if !elsewhere && !self.doings.works(healer, at) {
            self.turn_anew(healer, at);
        }
    }

    /// Somebody talks with him now.
    pub(crate) fn talked_with(&self, who: PersonId) -> bool {
        (self.doings.0.iter()).any(|d| d.with == Some(who) && d.verb.as_str() == verbs::verb::TALK)
    }

    /// Somebody else of his household cooks now or has gone to buy food.
    pub(crate) fn food_is_coming(&self, who: PersonId) -> bool {
        let brings = |d: &Doing| {
            d.verb.as_str() == verbs::verb::COOK
                || d.verb.as_str() == verbs::verb::BUY
                    && (d.effects.iter().any(|e| matches!(e, Effect::Food { .. }))
                        || d.posts.iter().any(|p| matches!(p, Post::InHand(..))))
        };
        let mut others = self.doings.0.iter().filter(|d| d.who != who && brings(d));
        let mine = crate::larder::holder(self, who);
        others.any(|d| crate::larder::holder(self, d.who) == mine)
    }
}

/// An act that goes on for a while and can be broken off. The others are over in a moment, or keep their own time: a walk
/// and a journey (`whereabouts`, `PlanExt::journey`), hands on a wound (`marks`).
pub(super) fn lasts(entry: &CatalogEntry) -> bool {
    matches!(entry.handler, Handler::Household | Handler::SeekCare) || entry.verb == BANDAGE
}

/// Since when a scene or a journey has him.
fn gone(st: &WorldState, who: PersonId) -> Option<Instant> {
    let p = st.people.get(who)?;
    p.held_since.or(p.ext.journey.as_ref().map(|j| j.depart))
}

/// Whom a scene, a journey or whoever drives him took out of what he was at left off then.
pub(crate) fn heed(st: &mut WorldState) {
    let mut cuts = Vec::new();
    for d in &st.doings.0 {
        let freed = st
            .people
            .get(d.who)
            .filter(|p| matches!(p.control, ControlKind::External(_)))
            .map(|p| p.plan.busy_until)
            .filter(|m| *m < d.end.minute().0)
            .map(Instant::at_minute);
        let by_two = [verbs::verb::TALK, SEEK_CARE].contains(&d.verb.as_str());
        let with = d.with.filter(|_| by_two).and_then(|w| gone(st, w));
        let at = [gone(st, d.who), freed, with];
        if let Some(at) = at.into_iter().flatten().min().filter(|at| *at < d.till) {
            cuts.push((d.who, at));
        }
    }
    for (who, at) in cuts {
        st.break_off(who, at);
    }
}

/// He begins: the time and the effort are his from now on, the food is before him. Everything else waits for the minutes
/// (`finish`). Err = it cannot be done, and nothing has changed.
pub(crate) fn begin(
    st: &mut WorldState,
    or: &WorldOracles,
    src: &EffectSource,
    effects: &[Effect],
    mut posts: Vec<Post>,
    (start, end): (Instant, Instant),
) -> SimResult<Vec<SimEvent>> {
    crate::effects::can_apply(st, effects, end)?;
    can_pay(st, effects, None)?;
    let who = src.actor;
    // What he was at is over.
    st.break_off(who, start);
    let mut out = Vec::new();
    if let Some(d) = st.doings.take(who) {
        out.extend(finish(st, or, d).events);
    }
    if src.verb.as_str() == verbs::verb::SLEEP {
        st.left_alone(who, start);
    }
    let (mut first, mut later, mut plates) = (Vec::new(), Vec::new(), Vec::new());
    let (mut met_min, mut cover_min) = (0, 0);
    for e in effects {
        match e {
            Effect::Need {
                need: we_contracts::scales::NeedKey::Fatigue,
                delta,
                ..
            } => {
                met_min += i64::from(*delta);
                cover_min += end.since(start).as_minutes_ceil();
                first.push(e.clone());
            }
            Effect::Need {
                need: we_contracts::scales::NeedKey::Sleep,
                ..
            }
            | Effect::Time { .. } => first.push(e.clone()),
            Effect::Food {
                from: FoodAt::Of(_),
                to: FoodAt::Out(we_contracts::lump::Sink::Eaten),
                ..
            } => {
                plates.extend(crate::larder::dish_up(st, or, e, start));
                // How it agrees with him hangs on what he eats of it.
                posts.retain(|p| !matches!(p, Post::Ill(_)));
            }
            _ => later.push(e.clone()),
        }
    }
    out.extend(apply_effects(st, or, &first, Some(src), end)?);
    st.doings.put(Doing {
        who,
        verb: src.verb.clone(),
        with: src.target,
        start,
        end,
        till: end,
        effects: later,
        posts,
        plates,
        met_min,
        cover_min,
    });
    if let Some(healer) = src.target.filter(|_| src.verb.as_str() == SEEK_CARE) {
        st.hands_free(healer, start);
    }
    Ok(out)
}

/// Whether everybody who gives in this batch, or only `of`, has the coin and the things now: nobody gives on what he is
/// only to get by it.
pub(super) fn can_pay(st: &WorldState, effects: &[Effect], of: Option<PersonId>) -> SimResult<()> {
    let mut due: std::collections::BTreeMap<PersonId, i64> = Default::default();
    let mut things: std::collections::BTreeMap<(PersonId, &GoodId), i64> = Default::default();
    for e in effects {
        match e {
            Effect::Money {
                from: Party::Person(p),
                amount,
                ..
            } if of.is_none_or(|o| o == *p) => *due.entry(*p).or_default() += amount.0,
            Effect::Thing {
                from: Party::Person(p),
                good,
                count,
                ..
            } if of.is_none_or(|o| o == *p) => {
                *things.entry((*p, good)).or_default() += i64::from(*count);
            }
            _ => {}
        }
    }
    for ((p, good), need) in things {
        let have = (st.people.get(p)).map_or(0, |p| p.econ.stock.count(good));
        if i64::from(have) < need {
            let good = good.to_string();
            return Err(SimError::Mind(MindError::StockNegative { good }));
        }
    }
    for (p, need) in due {
        let have = st.people.get(p).map_or(0, |p| p.econ.wallet.cash.0);
        if have < need {
            return Err(SimError::Mind(MindError::Overdraft { have, need }));
        }
    }
    Ok(())
}

/// Ends every act that is over by `by`, in the order of the instants.
pub(crate) fn settle(st: &mut WorldState, or: &WorldOracles, by: Instant) -> Vec<Settled> {
    let mut out = Vec::new();
    while let Some(d) = st.doings.due(by) {
        out.push(finish(st, or, d));
    }
    out
}

/// `who` leaves off at `at`, and what he was at is settled at once.
pub(crate) fn leave(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    st.break_off(who, at);
    let d = st.doings.take(who);
    d.map_or_else(Vec::new, |d| finish(st, or, d).events)
}

/// He has lived so much of it: that share comes to him and to whom he was with.
fn finish(st: &mut WorldState, or: &WorldOracles, d: Doing) -> Settled {
    let (who, at) = (d.who, d.till);
    let events = st.at_moment(at, |st| come(st, or, d));
    Settled { who, at, events }
}

fn come(st: &mut WorldState, or: &WorldOracles, d: Doing) -> Vec<SimEvent> {
    let (who, at) = (d.who, d.till);
    let (span, whole) = (at.since(d.start), d.end.since(d.start));
    let lived = Lived::of_time(span, whole);
    if !lived.is_whole() {
        give_back(st, &d, lived);
    }
    let mut out = Vec::new();
    let mut ok = true;
    let mut fx: Vec<Effect> = (d.effects.iter())
        .filter(|e| match e {
            Effect::Need { who, .. } | Effect::Mood { who, .. } => {
                st.people.get(*who).is_some_and(|p| p.core.alive)
            }
            _ => true,
        })
        .filter_map(|e| part_of(e, &d, lived, span, whole))
        .collect();
    if d.verb.as_str() == BANDAGE && !fx.is_empty() {
        // Up to now the cloth was no dressing: both live these minutes first.
        for p in [Some(who), d.with].into_iter().flatten() {
            out.extend(crate::daily::catch_up_person(st, or, p, at));
        }
        ok = fx.iter().all(|e| still_wanted(st, e));
        if !ok {
            fx.clear();
        }
    }
    let mut posts: Vec<Post> = (d.posts.iter())
        .filter_map(|p| post_part(st, or, p, &d, &fx, lived, span))
        .collect();
    fx.push(Effect::Time {
        who: ActorId::Person(who),
        spent: span,
    });
    let src = EffectSource {
        verb: d.verb.clone(),
        actor: who,
        target: d.with,
    };
    match crate::effects::apply_lived(st, or, &fx, Some(&src), at, lived) {
        Ok(ev) => out.extend(ev),
        // Somebody else has spent the coin or taken the thing meanwhile: nothing changes hands.
        Err(e) => {
            ok = false;
            posts.clear();
            if shortage_of(&e).is_none() {
                out.extend(engine_gap(
                    st,
                    "sim.action.effects",
                    &format!("{who:?}:{}", d.verb.as_str()),
                    &e.to_string(),
                ));
            }
        }
    }
    for plate in d.plates {
        let (ate, ill) = crate::larder::eat_up(st, who, plate, lived.share(), d.start);
        out.extend(ate.map(|e| SimEvent::Applied {
            owner: e.owner().key().to_string(),
            effect: Box::new(e),
        }));
        if let Some(course) = ill {
            crate::larder::fall_ill(st, who, course);
        }
    }
    let asked = posts.iter().any(|p| matches!(p, Post::Dress(..)));
    let came = apply_posts(st, or, who, &posts, at, lived);
    ok &= !asked || !came.is_empty();
    out.extend(came);
    // That an act took its minutes is in its own row.
    if !(lived.is_whole() && ok) {
        let left = SimEvent::LeftOff {
            who,
            verb: d.verb,
            start: d.start,
            at,
            whole: lived.is_whole(),
            done: ok,
        };
        out.insert(0, left);
    }
    out
}

/// The effort of the minutes he did not live, and the sleep he did not sleep, are not his.
fn give_back(st: &mut WorldState, d: &Doing, lived: Lived) {
    let Some(p) = st.people.get_mut(d.who) else {
        return;
    };
    let x = &mut p.ext;
    x.met_min = (x.met_min - (d.met_min - lived.cost(d.met_min))).max(0);
    x.met_cover_min = (x.met_cover_min - (d.cover_min - lived.cost(d.cover_min))).max(0);
    if d.verb.as_str() == verbs::verb::SLEEP {
        x.woke = x.woke.min(d.till.minute().0);
    }
    // His hands are free again.
    let free = p.body_s(d.till);
    if let (Some(till), Some(b)) = (free, p.body.as_mut()) {
        b.hands_busy_till_s = b.hands_busy_till_s.min(till);
    }
}

/// Whether the wound this dressing is for is still there and still wants one.
fn still_wanted(st: &WorldState, e: &Effect) -> bool {
    let Effect::Aid {
        who: ActorId::Person(p),
        wound,
        ..
    } = e
    else {
        return true;
    };
    let b = st.people.get(*p).and_then(|p| p.body.as_ref());
    b.is_some_and(|b| {
        let mut wounds = b.wounds.iter().filter(|w| w.id.0 == wound.0);
        b.vit.alive && wounds.any(we_body::body::Body::wants_dressing)
    })
}

/// What the lived share of an act gives and takes of this effect of the whole. None = nothing.
fn part_of(e: &Effect, d: &Doing, lived: Lived, span: Span, whole: Span) -> Option<Effect> {
    use we_contracts::scales::NeedKey;
    if lived.is_whole() {
        return Some(e.clone());
    }
    if lived.nothing() {
        return None;
    }
    let eats = d.verb.as_str() == verbs::verb::EAT;
    Some(match e {
        Effect::Need {
            who,
            need: NeedKey::Hunger,
            delta,
        } => Effect::Need {
            who: *who,
            need: NeedKey::Hunger,
            delta: Some(lived.of(i64::from(*delta)) as i32).filter(|k| *k != 0)?,
        },
        // By how much they are met the router tells (`effects::apply_lived`).
        Effect::Need {
            need: NeedKey::Thirst | NeedKey::Hygiene | NeedKey::Social,
            ..
        } => e.clone(),
        Effect::Mood { who, axis, delta } => {
            // Rest and work give their mood in the first hours.
            let lived = verbs::mood_minutes(d.verb.as_str()).map_or(lived, |m| {
                let full = Span(whole.0.min(Span::minutes(i64::from(m)).0));
                Lived::of_time(span, full)
            });
            Effect::Mood {
                who: *who,
                axis: *axis,
                delta: Some(lived.of(i64::from(*delta)) as i16).filter(|m| *m != 0)?,
            }
        }
        // In a cookshop he eats and pays so much of the dish; the rest stays there.
        Effect::Food {
            from: from @ FoodAt::Market(_),
            to,
            spec,
            grams,
        } if eats => Effect::Food {
            from: *from,
            to: *to,
            spec: spec.clone(),
            grams: Some(lived.of(i64::from(*grams)) as u32).filter(|g| *g > 0)?,
        },
        Effect::Money { from, to, amount } if eats => Effect::Money {
            from: *from,
            to: *to,
            amount: Money(lived.cost(amount.0)),
        },
        // First the handwork, then the fire: so long the food was over it.
        Effect::Cook {
            who,
            by,
            spec,
            grams,
            way,
            seconds,
        } => {
            let hand = whole.as_seconds_f64() - 60.0 * f64::from(seconds.div_ceil(60));
            let over = (span.as_seconds_f64() - hand).min(f64::from(*seconds));
            Effect::Cook {
                who: *who,
                by: *by,
                spec: spec.clone(),
                grams: *grams,
                way: way.clone(),
                seconds: Some(over.floor()).filter(|s| *s >= 1.0)? as u32,
            }
        }
        _ => return None,
    })
}

/// The same of what is no effect of the router.
fn post_part(
    st: &WorldState,
    or: &WorldOracles,
    p: &Post,
    d: &Doing,
    fx: &[Effect],
    lived: Lived,
    span: Span,
) -> Option<Post> {
    if lived.is_whole() {
        return Some(p.clone());
    }
    if lived.nothing() {
        return None;
    }
    match p {
        Post::Talk(t) => Some(Post::Talk(*t)),
        Post::Worked(seconds) => Some(Post::Worked(seconds.min(span.as_seconds_f64()))),
        Post::Sleep { start_min, minutes } => Some(Post::Sleep {
            start_min: *start_min,
            minutes: (*minutes).min(span.as_minutes_floor().max(0) as u32),
        }),
        // What he ate of the dish.
        Post::Ill(_) => fx.iter().find_map(|e| match e {
            Effect::Food {
                from, spec, grams, ..
            } => crate::larder::ill_of(st, or, d.who, *from, spec, *grams, d.start).map(Post::Ill),
            _ => None,
        }),
        Post::RentPaid(_) | Post::InHand(..) | Post::Bought(..) | Post::Dress(..) => None,
    }
}

#[cfg(test)]
mod tests;
