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
    fn cut(&mut self, who: PersonId, at: Instant) {
        if !self.0.iter().any(|d| d.who == who && d.till > at) {
            return;
        }
        if let Some(mut d) = self.take(who) {
            d.till = at.max(d.start);
            self.put(d);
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
    pub who: PersonId,
    pub at: Instant,
    pub events: Vec<SimEvent>,
}

impl WorldState {
    /// Something breaks off what `who` is at; he has what he lived of it.
    pub(crate) fn break_off(&mut self, who: PersonId, at: Instant) {
        self.doings.cut(who, at);
    }

    /// `who` goes away, falls asleep or senseless at `at`: whoever talks with him stands alone and turns to something else.
    pub(crate) fn left_alone(&mut self, who: PersonId, at: Instant) {
        let talkers: Vec<PersonId> = (self.doings.0.iter())
            .filter(|d| d.with == Some(who) && d.verb.as_str() == verbs::verb::TALK && d.till > at)
            .map(|d| d.who)
            .collect();
        for t in talkers {
            self.break_off(t, at);
            self.free_from(t, at);
            if (self.people.get(t)).is_some_and(|p| p.control == ControlKind::Npc) {
                self.fallen.push((t, at));
            }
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

/// Whom a scene, a journey or whoever drives him took out of what he was at left off then.
pub(crate) fn heed(st: &mut WorldState) {
    let gone = |who: PersonId| {
        let p = st.people.get(who)?;
        p.held_since.or(p.ext.journey.as_ref().map(|j| j.depart))
    };
    let mut cuts = Vec::new();
    for d in &st.doings.0 {
        let freed = st
            .people
            .get(d.who)
            .filter(|p| matches!(p.control, ControlKind::External(_)))
            .map(|p| p.plan.busy_until)
            .filter(|m| *m < d.end.minute().0)
            .map(Instant::at_minute);
        let with = d.with.filter(|_| d.verb.as_str() == verbs::verb::TALK);
        let at = [gone(d.who), freed, with.and_then(gone)];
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
pub(super) fn begin(
    st: &mut WorldState,
    or: &WorldOracles,
    src: &EffectSource,
    effects: &[Effect],
    mut posts: Vec<Post>,
    (start, end): (Instant, Instant),
) -> SimResult<Vec<SimEvent>> {
    crate::effects::can_apply(st, effects, end)?;
    can_pay(st, effects)?;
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
    Ok(out)
}

/// Whether everybody who pays in this batch has the coin now.
fn can_pay(st: &WorldState, effects: &[Effect]) -> SimResult<()> {
    let mut due: std::collections::BTreeMap<PersonId, i64> = Default::default();
    for e in effects {
        if let Effect::Money {
            from: Party::Person(p),
            amount,
            ..
        } = e
        {
            *due.entry(*p).or_default() += amount.0;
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
    let free = p.body_min(d.till);
    if let (Some(min), Some(b)) = (free, p.body.as_mut()) {
        b.hands_busy_till_s = b.hands_busy_till_s.min(min * 60.0);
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
