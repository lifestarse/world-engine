//! \[NEW\] What people know of the doors they do not stand before and of the healers they do not see: what they did, saw or
//! found themselves, and what they were told. It is in the ledger of their minds (`we_perception`), goes by its forgetting,
//! and is passed on in talk with the time when it was seen so. Of what nobody has told him he has no doubt: the door is open,
//! the healer is where his hours have him. The world as it is stops him on the spot, and then he knows.
use crate::agents::{people_at, where_at};
use crate::contacts::{awake_at, together};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_contracts::keys::{DoorId, FactId};
use we_contracts::scales::DoorState;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, LocalTime, Span};
use we_perception::knowledge::ledger::Belief;
use we_perception::knowledge::refs::PersonRef;
use we_perception::knowledge::salience::{salience, SalienceEvent};
use we_perception::knowledge::{Learn, Value};
use we_perception::KnowledgeError;

/// A door on a way that keeps somebody out.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Shut {
    door: DoorId,
    /// Where he stands before it.
    pub before: PlaceId,
    /// So much of the way is behind him there.
    share: f64,
}

impl Shut {
    /// Whole minutes to the door of a way of `road` minutes.
    pub fn minutes(&self, road: i64) -> i64 {
        ((road as f64 * self.share).ceil() as i64).clamp(0, road.max(0))
    }
}

fn door_fact(d: DoorId) -> Option<FactId> {
    FactId::new(format!("place.{}.door", PlaceId(d.0))).ok()
}

fn healer_fact(h: PersonId, what: &str) -> Option<FactId> {
    let who = PersonRef::actor(ActorId::Person(h)).slug();
    FactId::new(format!("about.{who}.{what}")).ok()
}

/// He finds it so at `at`, whatever he thought before. `his`: it stood in his own way, and weighs with him as what befalls
/// himself (`salience`); else he has only seen it.
fn note(
    st: &mut WorldState,
    who: PersonId,
    (fact, value): (Option<FactId>, &str),
    his: bool,
    at: Instant,
) {
    let Some(fact) = fact else {
        return;
    };
    let me = ActorId::Person(who);
    let held = st.knowledge.belief(me, &fact, at);
    let mut l = Learn::new(fact, Value::text(value), at)
        .with_imp(salience(
            &SalienceEvent {
                involves_me: his,
                ..Default::default()
            },
            None,
        ))
        .with_as_of(at);
    l.supersedes = held.map(|b| b.record.id);
    match st.knowledge.learn(me, l) {
        Ok(_) | Err(KnowledgeError::Dead) => {}
        Err(e) => {
            let _ = st.gap("sim.known.not_learnt", format!("{who:?}:{e}"));
        }
    }
}

/// The first door on the way from `from` to `to` that `locked` says is locked and that keeps `who` out. Going out of a
/// place its bolt is opened from inside; going in needs a key. A closed door that is not locked is opened and shut again on
/// the way (seconds, below the whole minutes of a road) and keeps its state.
fn shut_by(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    (from, to): (PlaceId, PlaceId),
    locked: impl Fn(DoorId) -> bool,
) -> Option<Shut> {
    let g = or.place_graph(st.people.get(who)?.core.site)?;
    let opts = Default::default();
    let r = we_space::route::route(g, from, to, &opts);
    let m = |links: &[usize]| links.iter().map(|i| opts.weight(&g.links[*i])).sum::<f64>();
    // `r.places[k]` is where link k starts.
    r.links
        .iter()
        .zip(&r.places)
        .enumerate()
        .find_map(|(k, (i, before))| {
            let door = g.links[*i].door_id?;
            let keeps_out = crate::marks::door_of(*before) != door
                && locked(door)
                && !crate::ports::holds_key(st, or, ActorId::Person(who), door);
            let all = m(&r.links);
            keeps_out.then(|| Shut {
                door,
                before: *before,
                share: if all > 0.0 {
                    m(&r.links[..k]) / all
                } else {
                    0.0
                },
            })
        })
}

/// The locked door that stops `who` on the way, as the doors are now.
pub fn shut_on(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    from: PlaceId,
    to: PlaceId,
) -> Option<Shut> {
    let locked = |d| st.marks.door_now(d) == DoorState::Locked;
    if !st.marks.doors.keys().any(|d| locked(*d)) {
        return None;
    }
    shut_by(st, or, who, (from, to), locked)
}

/// Whether `who` takes the way for barred by a locked door, by what he knows at `at`.
pub fn thinks_barred(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    from: PlaceId,
    to: PlaceId,
    at: Instant,
) -> bool {
    knows_of_doors(st, who)
        && shut_by(st, or, who, (from, to), |d| {
            thinks_locked(st, or, who, d, at)
        })
        .is_some()
}

/// Nearly nobody has ever heard of a locked door, and the way is not looked up for him.
fn knows_of_doors(st: &WorldState, who: PersonId) -> bool {
    st.marks.tries.contains_key(&who)
        || FactId::new("place.0").ok().is_some_and(|first| {
            let mem = st.knowledge.memory(ActorId::Person(who));
            mem.and_then(|m| m.records.range(first..).next())
                .is_some_and(|(f, _)| f.as_str().starts_with("place."))
        })
}

/// What he remembers of a locked door: as of when it was so. None = nothing, or that it was not.
fn locked_as_of(st: &WorldState, who: PersonId, d: DoorId, at: Instant) -> Option<Instant> {
    let tried = st
        .marks
        .tries
        .get(&who)
        .filter(|(x, t)| *x == d && *t <= at);
    if let Some((_, t)) = tried {
        return Some(*t);
    }
    st.knowledge
        .belief(ActorId::Person(who), &door_fact(d)?, at)
        .filter(|b| b.value.as_str() == Some(DoorState::Locked.key()))
        .map(|b| b.as_of())
}

/// Whether `who` takes the door for locked at `at`: he knows that it was, and nobody who has its key has got up behind it,
/// come home or come to work there since, by his hours. Where nobody lives or works he thinks so as long as he remembers.
pub fn thinks_locked(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    d: DoorId,
    at: Instant,
) -> bool {
    let Some(since) = locked_as_of(st, who, d, at) else {
        return false;
    };
    let door = (st.people.get(who))
        .and_then(|p| or.place_graph(p.core.site))
        .and_then(|g| g.door(d).ok());
    let mut keys = door.into_iter().flat_map(|d| &d.key_holders);
    !keys.any(|k| {
        k.person()
            .filter(|k| *k != who)
            .is_some_and(|k| turns_up(st, or, k, Some(PlaceId(d.0)), since, at))
    })
}

/// Whether the hours of `who` have him get up, come home or come to work in (since, at]; `where_`: at that place.
fn turns_up(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    where_: Option<PlaceId>,
    since: Instant,
    at: Instant,
) -> bool {
    let Some(p) = st.people.get(who).filter(|p| p.core.alive) else {
        return false;
    };
    let then = st.clock_of(who).local(since);
    let here = |place: Option<PlaceId>| where_.is_none_or(|x| place == Some(x));
    let job = p.econ.job.as_ref().filter(|j| j.employed());
    let hours = job.and_then(|j| Some((j.place, j.shift.as_ref()?.to_std(then.day_minutes))));
    let (home, work) = (here(p.ext.home), here(hours.and_then(|(w, _)| w)));
    let up = home.then(|| crate::lacks::waking(st, or, who, since).wake);
    let back = hours.filter(|(w, _)| home && *w != p.ext.home);
    let comes = hours.filter(|_| work);
    let turns = [up, back.map(|(_, h)| h.1), comes.map(|(_, h)| h.0)];
    turns.into_iter().flatten().any(|std| {
        let minute = i64::from(LocalTime::from_std(std, then.day_minutes));
        let day = i64::from(then.day_minutes.max(1));
        let to = (minute - i64::from(then.minute) - 1).rem_euclid(day) + 1;
        at.since(since) >= Span::minutes(to)
    })
}

/// He comes to the door that keeps him out at `at` and tries it then.
pub fn comes_to(st: &mut WorldState, who: PersonId, shut: &Shut, at: Instant) {
    st.marks.tries.insert(who, (shut.door, at));
}

/// What `who` sees of doors at `at`: that the one he came to is locked, and that the one he is behind is not any more.
pub(crate) fn looks(st: &mut WorldState, who: PersonId, at: Instant) {
    if let Some((d, t)) = st.marks.tries.get(&who).copied().filter(|(_, t)| *t <= at) {
        st.marks.tries.remove(&who);
        note(st, who, (door_fact(d), DoorState::Locked.key()), true, t);
    }
    if !knows_of_doors(st, who) {
        return;
    }
    let Some(d) = where_at(st, who, at).map(crate::marks::door_of) else {
        return;
    };
    let now = st.marks.door_now(d);
    if now != DoorState::Locked && locked_as_of(st, who, d, at).is_some() {
        note(st, who, (door_fact(d), now.key()), false, at);
    }
}

/// `looks` of everybody who has tried a door by `at`.
pub(crate) fn all_look(st: &mut WorldState, at: Instant) {
    let tried = st.marks.tries.iter().filter(|(_, (_, t))| *t <= at);
    for who in tried.map(|(who, _)| *who).collect::<Vec<_>>() {
        looks(st, who, at);
    }
}

/// The door `d` gets another state at `at`: who stands on either side of it, awake, sees it, and who is on his way through
/// it without a key comes to a locked door.
pub(crate) fn turned(
    st: &mut WorldState,
    or: &WorldOracles,
    d: DoorId,
    to: DoorState,
    at: Instant,
) -> Vec<SimEvent> {
    // Who tried it before found it as it was; who comes later finds it as it is.
    all_look(st, at);
    if to != DoorState::Locked {
        st.marks.tries.retain(|_, (x, _)| *x != d);
    }
    let inside = PlaceId(d.0);
    let found = st.sites.iter().find_map(|(site, _)| {
        let links = &or.place_graph(site)?.links;
        let l = links.iter().find(|l| l.door_id == Some(d))?;
        Some((site, if l.a == inside { l.b } else { l.a }))
    });
    let mut by = people_at(st, inside, at);
    by.extend(
        found
            .into_iter()
            .flat_map(|(_, out)| people_at(st, out, at)),
    );
    for who in by {
        let news = to == DoorState::Locked || locked_as_of(st, who, d, at).is_some();
        if news && awake_at(st, who, at) {
            note(st, who, (door_fact(d), to.key()), false, at);
        }
    }
    match found {
        Some((site, _)) if to == DoorState::Locked => stop_walkers(st, or, site, d, at),
        _ => Vec::new(),
    }
}

/// Who walks to the door `d`, now locked, and has no key stands before it when he comes there, and what waited for him
/// behind it is not begun.
fn stop_walkers(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    d: DoorId,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    for who in st.residents(site) {
        let me = ActorId::Person(who);
        let Some(w) = st.whereabouts.walk_at(me, at) else {
            continue;
        };
        let Some(shut) = shut_by(st, or, who, (w.frm, w.to), |x| x == d) else {
            continue;
        };
        let road = w.arrive.since(w.depart).as_minutes_ceil();
        let when = w.depart.saturating_add(Span::minutes(shut.minutes(road)));
        // He is through already.
        if when < at {
            continue;
        }
        let when = when.min(w.arrive);
        // He has not come to work.
        let (job, day) = (w.arrive, st.clock_of(who).local(w.arrive));
        if let Some(p) = st.people.get_mut(who) {
            let came = p.econ.job.as_ref().and_then(|j| j.place) == Some(w.to);
            if came && p.ext.arrived_work == Some((day.day, day.minute)) && job > when {
                p.ext.arrived_work = None;
            }
        }
        st.whereabouts.relocate(me, shut.before, None, when);
        st.free_from(who, when);
        comes_to(st, who, &shut, when);
        out.push(SimEvent::Arrived {
            who: me,
            place: shut.before,
            at: when,
        });
    }
    out
}

/// What he remembers of the healer `h` under `what`.
fn of_healer(
    st: &WorldState,
    who: PersonId,
    h: PersonId,
    what: &str,
    at: Instant,
) -> Option<Belief> {
    st.knowledge
        .belief(ActorId::Person(who), &healer_fact(h, what)?, at)
}

/// Where `who` found a healer, and where not.
const AT: &str = "at";
const NOT_AT: &str = "not_at";
/// Why the healer could do nothing for him.
const NO_CARE: &str = "no_care";

/// Where `who` looks for the healer `h` at `at`: beside him if he sees him, else where he found him last, else where the
/// hours of `h` have him, at work or at home. None = he would look where he has not found him since `h` last went about.
pub(crate) fn looks_for(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    h: PersonId,
    at: Instant,
) -> Option<PlaceId> {
    let here = where_at(st, who, at);
    if together(st, who, h, at) {
        return here;
    }
    let missed = of_healer(st, who, h, NOT_AT, at);
    let found = of_healer(st, who, h, AT, at)
        .filter(|b| missed.as_ref().is_none_or(|m| b.as_of() > m.as_of()))
        .and_then(|b| b.value.as_str()?.parse().ok())
        .filter(|p| Some(*p) != here);
    found.or_else(|| {
        let (work, home) = crate::agents::by_hours(st, h, at)?;
        let place = Some(work.unwrap_or(home)).filter(|p| Some(*p) != here)?;
        let gone = missed
            .filter(|m| m.value.as_str() == Some(place.to_string().as_str()))
            .is_some_and(|m| !turns_up(st, or, h, None, m.as_of(), at));
        (!gone).then_some(place)
    })
}

/// What `who` remembers of why `h` could do nothing for him, until the hours of `h` have him get up or go about again.
pub(crate) fn no_care(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    h: PersonId,
    at: Instant,
) -> Option<String> {
    of_healer(st, who, h, NO_CARE, at)
        .filter(|b| !turns_up(st, or, h, None, b.as_of(), at))
        .and_then(|b| b.value.as_str().map(str::to_string))
}

/// `who` has come to `place` for the healer `h` at `at`. Gives whether he found him.
pub(crate) fn comes_for(
    st: &mut WorldState,
    who: PersonId,
    h: PersonId,
    place: PlaceId,
    at: Instant,
) -> bool {
    let found = where_at(st, who, at) == Some(place) && together(st, who, h, at);
    let what = if found { AT } else { NOT_AT };
    let place = place.to_string();
    note(st, who, (healer_fact(h, what), &place), !found, at);
    found
}

/// The healer `h`, before whom `who` stands, can do nothing for him: `why`.
pub(crate) fn sent_away(st: &mut WorldState, who: PersonId, h: PersonId, why: &str, at: Instant) {
    note(st, who, (healer_fact(h, NO_CARE), why), true, at);
}
