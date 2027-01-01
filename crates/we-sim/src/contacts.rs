//! Off-screen contact \[NEW\] (life:WB-12): the talks of a day nobody simulated in detail, by the
//! rules of the active path. When somebody talks and to whom is the choice of the NPC queue
//! (`agents::agent_view`, we-mind `best_roles` and `talk_target`), and what a talk does is the talk
//! rule of ties (s07 ties, w1 3.13).
use crate::action::{Lived, RefusalCode};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, Person, WorldState};
use std::collections::{BTreeMap, BTreeSet};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, LocalDay, Span};
use we_core::units::Money;
use we_mind::agency::choose::{best_roles, talk_target, AgentView};
use we_mind::agency::schedule::{sleep_len, Role};
use we_mind::det::{det_unit, D_QUARREL};
use we_mind::events::{Memory, MindEvent, MoodChanged, TieChanged};
use we_mind::mind::traits::Trait;
use we_mind::person::money::SitePrices;
use we_mind::person::ties::TieAxis;
use we_mind::person::verbs::{plan_verb, verb, vkey, VerbArgs};
use we_perception::glue::rumor_stream;
use we_perception::knowledge::rumor::{meet, Meeting};
use we_perception::knowledge::{PersonRef, Tie};
use we_perception::KnowledgeError;
use we_space::whereabouts::Spot;

/// Whether a person goes about its own daily life: alive, with a body, driven by the NPC loop, and not a
/// soldier in a squad, a prisoner, in the cast of a scene or on the road to another settlement. On an Active site
/// these are the `agents::actors`; off screen they are the ones who talk and are talked to. The unconscious keep
/// their turns: nobody would notice otherwise that they came to.
pub(crate) fn goes_about(st: &WorldState, pid: PersonId) -> bool {
    st.people.get(pid).is_some_and(|p| {
        p.core.alive
            && p.control == ControlKind::Npc
            && p.body.is_some()
            && p.ext.squad.is_none()
            && p.scene_held.is_none()
            && !p.on_road()
    }) && !crate::law::in_custody(st, pid)
}

/// Whether a person was born and not yet dead at minute `m`: the day is lived in one piece, so the
/// `alive` flag alone would let a person talk before its birth, or after a death nobody has settled yet.
fn lives_at(st: &WorldState, pid: PersonId, m: i64) -> bool {
    let t = Instant::at_minute(m);
    st.people
        .get(pid)
        .is_some_and(|p| p.core.born <= t && t < p.core.dies)
}

/// Whether minute `m` is one the person can spend off screen: it lives (`lives_at`), and the hours around `m` went by
/// without a decision of its own (`PlanExt.off`) or, on a day nobody ran, what it did on screen ended by then. A site
/// that leaves the focus in the middle of a day has lived the hours before already.
fn off_screen_at(st: &WorldState, pid: PersonId, m: i64, watched: bool) -> bool {
    lives_at(st, pid, m)
        && st.people.get(pid).is_some_and(|p| {
            p.ext.off.holds(m)
                || (!watched
                    && p.ext
                        .onscreen
                        .is_none_or(|end| end <= Instant::at_minute(m)))
        })
}

/// Whether he lies in a sleep at `at`. Less than a minute is the rounding of the anchor: that sleep is over.
pub(crate) fn abed(p: &Person, at: Instant) -> bool {
    let (Some(t), Some(b)) = (p.body_min(at), p.body.as_ref()) else {
        return false;
    };
    let s = &b.needs.sleep;
    s.asleep && s.since <= t && s.until - t >= 1.0
}

/// Conscious, asleep or awake. Nobody without a body is.
pub(crate) fn conscious(st: &WorldState, pid: PersonId) -> bool {
    st.people
        .get(pid)
        .and_then(|p| p.body.as_ref())
        .is_some_and(|b| b.vit.conscious())
}

/// Awake and conscious at `at`. Nobody without a body is.
pub fn awake_at(st: &WorldState, pid: PersonId, at: Instant) -> bool {
    conscious(st, pid) && st.people.get(pid).is_some_and(|p| !abed(p, at))
}

/// At one place at `at`. A site whose people stand nowhere has no places: it is one place. On the way, or one
/// placed and the other not = apart.
pub(crate) fn together(st: &WorldState, a: PersonId, b: PersonId, at: Instant) -> bool {
    let site = |p| st.people.get(p).map(|x| x.core.site);
    let spot = |p| st.whereabouts.spot_at(ActorId::Person(p), at);
    site(a).is_some()
        && site(a) == site(b)
        && match (spot(a), spot(b)) {
            (None, None) => true,
            (Some(Spot::At(x)), Some(Spot::At(y))) => x == y,
            _ => false,
        }
}

/// Can `a` talk to `b` at `at`? The one test, for the choice of a partner and for the act.
pub(crate) fn can_talk(
    st: &WorldState,
    or: &WorldOracles,
    a: PersonId,
    b: PersonId,
    at: Instant,
) -> Result<(), RefusalCode> {
    in_reach(st, a, b, at)?;
    let view = view_at_his_place(st, or, a, at);
    let away = view.is_some_and(|v| !crate::senses::perceives(st, or, &v, b));
    if away {
        Err(RefusalCode::TargetAway)
    } else {
        Ok(())
    }
}

/// What `pid` takes in the people round him with; None = he has no place, or his senses are not known.
fn view_at_his_place<'a>(
    st: &WorldState,
    or: &'a WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<crate::senses::View<'a>> {
    let here = crate::agents::where_at(st, pid, at)?;
    crate::senses::view_of(st, or, pid, here, at)
}

/// `can_talk` but for the senses: that one is there, does not hide and is awake.
fn in_reach(st: &WorldState, a: PersonId, b: PersonId, at: Instant) -> Result<(), RefusalCode> {
    let (Some(x), Some(y)) = (st.people.get(a), st.people.get(b)) else {
        return Err(RefusalCode::TargetUnknown);
    };
    if !y.core.alive {
        return Err(RefusalCode::TargetUnknown);
    }
    // A scene, a squad, a cell and a road are places of their own.
    let apart = x.scene_held != y.scene_held
        || x.ext.squad.is_some() != y.ext.squad.is_some()
        || crate::law::in_custody(st, a) != crate::law::in_custody(st, b)
        || x.on_road()
        || y.on_road();
    // Who hides from him is not there for him.
    if apart || !together(st, a, b, at) || st.hidden_from(ActorId::Person(b), ActorId::Person(a)) {
        return Err(RefusalCode::TargetAway);
    }
    if awake_at(st, b, at) {
        Ok(())
    } else {
        Err(RefusalCode::TargetAsleep)
    }
}

/// \[NEW\] Does `who` bear `of` a grudge or fear him so much that he does not talk to him? His face says so before a word is
/// said: the one test, for the choice of a partner and for the act.
pub(crate) fn turns_away(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    of: PersonId,
    pm: i64,
) -> bool {
    crate::agents::regard(st, or, who, of, pm).is_some_and(|v| v < or.mind.agency.partner_floor)
}

/// Those of `actors` whom `pid` can talk to at its minute `pm` and who talk to him.
pub(crate) fn partners(
    st: &WorldState,
    or: &WorldOracles,
    actors: &[PersonId],
    pid: PersonId,
    pm: i64,
) -> Vec<PersonId> {
    let at = Instant::at_minute(pm);
    let there: Vec<PersonId> = actors
        .iter()
        .copied()
        .filter(|o| *o != pid && in_reach(st, pid, *o, at).is_ok())
        .filter(|o| !turns_away(st, or, *o, pid, pm))
        .collect();
    if there.is_empty() {
        return there;
    }
    // His senses are worked out once for all of them.
    let Some(v) = view_at_his_place(st, or, pid, at) else {
        return there;
    };
    there
        .into_iter()
        .filter(|o| crate::senses::perceives(st, or, &v, *o))
        .collect()
}

/// One person on the walk through an off-screen day.
struct Walker {
    /// Free again at.
    t: i64,
    ate: i64,
    drank: i64,
    woke: i64,
    washed: i64,
    talked: i64,
    last: Option<Role>,
    /// None = the people of the site stand nowhere.
    here: Option<PlaceId>,
    eve: AgentView,
    today: AgentView,
}

/// The whole minutes of the local day of length `len` that ends at `at`, \[start, end): neighbouring days share none and
/// lose none.
fn day_span(len: Span, at: Instant) -> (i64, i64) {
    let first = |t: Instant| t.minute().0 + i64::from(t.ms_in_minute() > 0);
    (first(at.saturating_add(-len)), first(at))
}

/// The talks `ids` start on the local day `day` that ends at `at`, in (minute, person) order, each with those who are at
/// the same place and awake at that minute. All residents walk the day together, by the choices of the NPC queue
/// (`best_roles`: windows of the day, needs, traits, mood) one after the other, each lasting as long as its verb, and
/// each done where the watched act would take him. A choice that only counts minutes of a need would miss the free hours,
/// in which a talkative person talks again and again. The person eats, washes and sleeps when it wants to; rent, fear and
/// wounds are not its business here. The walk begins a day earlier, at the midnight after a normal waking day
/// (`waking_day`) with every other need met, so that the day does not depend on what was simulated before it, and a night
/// shift needs no special case. The sleep pressure is the time awake of the walk, not the one the body has now. It reads
/// no `onscreen` and no tie, so a split skip plans the same day.
fn planned_talks(
    st: &WorldState,
    or: &WorldOracles,
    ids: &[PersonId],
    len: Span,
    day: LocalDay,
    at: Instant,
) -> Vec<(i64, PersonId, Vec<PersonId>)> {
    let (start, end) = day_span(len, at);
    let len = (end - start).max(1);
    let from = start - len;
    let mut walk: BTreeMap<PersonId, Walker> = ids
        .iter()
        .map(|pid| {
            let noon = |t: i64| crate::agents::agent_view(st, or, &[], *pid, t + len / 2);
            let eve = noon(from);
            // The night before is spent under the own roof, else where he stands.
            let here = crate::agents::where_at(st, *pid, at).map(|now| {
                crate::action::roof_of(st, *pid, Instant::at_minute(from)).unwrap_or(now)
            });
            let woke = from - i64::from(eve.waking.awake_min(eve.day_minutes));
            (
                *pid,
                Walker {
                    t: from,
                    ate: from,
                    drank: from,
                    woke,
                    washed: from,
                    talked: from,
                    last: None,
                    here,
                    eve,
                    today: noon(start),
                },
            )
        })
        .collect();
    let mut ready: BTreeSet<(i64, PersonId)> = ids.iter().map(|p| (from, *p)).collect();
    let mut out = Vec::new();
    while let Some((t, pid)) = ready.pop_first() {
        if t >= end {
            break;
        }
        let (Some(w), Some(p)) = (walk.get(&pid), st.people.get(pid)) else {
            continue;
        };
        let there = |o: &PersonId| {
            *o != pid
                && lives_at(st, *o, t)
                && walk
                    .get(o)
                    .is_some_and(|x| x.here == w.here && !(x.last == Some(Role::Sleep) && x.t > t))
        };
        // For the choice it only matters whether there is somebody.
        let one: Vec<PersonId> = ids.iter().copied().find(|o| there(o)).into_iter().collect();
        let since = |m: i64| Some((t - m).clamp(0, i64::from(u32::MAX)) as u32);
        let base = if t < start { &w.eve } else { &w.today };
        let view = AgentView {
            pm: t,
            last: w.last,
            food_min: since(w.ate),
            drink_min: since(w.drank),
            awake_min: since(w.woke),
            sleep_pressure_min: None,
            wash_min: since(w.washed),
            talk_min: since(w.talked),
            rent_overdue_min: None,
            fear: 0.0,
            // A healthy body is not stepped on a folded day, so its cold, heat and pain of this midnight say nothing
            // about the day: only an illness keeps him in.
            body: we_mind::agency::choose::BodyNeeds {
                ill: base.body.ill,
                ..Default::default()
            },
            partners: one,
            ..base.clone()
        };
        let minute = st.clock_of(pid).local(Instant::at_minute(t)).minute;
        let role = best_roles(&view, minute, &or.mind)
            .into_iter()
            .map(|(r, _)| r)
            .find(|r| {
                !matches!(r, Role::Housing | Role::Flee | Role::Help | Role::Care)
                    && (*r != Role::Talk || !view.partners.is_empty())
            })
            .unwrap_or(Role::Rest);
        // The key of each of these roles is its verb.
        let args = if role == Role::Sleep {
            VerbArgs {
                minutes: Some(sleep_len(
                    view.day_minutes,
                    crate::life::human_age(or, &p.core, Instant::at_minute(t)),
                )),
                ..VerbArgs::default()
            }
        } else if let (Role::Work, Some(hours)) = (role, view.shift_std) {
            let left = crate::lacks::work_left(&view.waking, hours, minute, view.day_minutes);
            VerbArgs {
                minutes: Some(left.clamp(30, 720)),
                ..VerbArgs::default()
            }
        } else {
            VerbArgs::default()
        };
        let planned = plan_verb(
            &vkey(role.key()),
            &args,
            &p.econ,
            SitePrices::normal(Money::ZERO),
            day,
        )
        .map_or(0, |plan| plan.minutes);
        let slot = i64::from(planned.max(or.mind.agency.min_minutes).max(1));
        if role == Role::Talk && t >= start {
            out.push((t, pid, ids.iter().copied().filter(|o| there(o)).collect()));
        }
        // Where the watched act would take him; the roads take no minutes here.
        let to = w.here.and_then(|h| {
            crate::action::commute_from(st, pid, role.key(), Instant::at_minute(t), h)
        });
        let Some(w) = walk.get_mut(&pid) else {
            continue;
        };
        w.here = to.or(w.here);
        match role {
            Role::Eat => w.ate = t,
            Role::Drink => w.drank = t,
            Role::Wash => w.washed = t,
            Role::Sleep => w.woke = t + slot,
            Role::Talk => w.talked = t,
            Role::Work | Role::Rest | Role::Housing | Role::Flee | Role::Help | Role::Care => {}
        }
        w.last = Some(role);
        w.t = t + slot;
        ready.insert((w.t, pid));
    }
    out
}

/// The talk rule of ties for one talk of `a` with `b` at minute `m` (w1 3.13): both sides shift unless
/// the tie changed less than `talk_gap_min` ago; kin start from their kin base, not from 0 (w1 3.18).
/// The one tie rule of a talk, for the acts, the off-screen day and the scenes. Who knows the other has met him again;
/// names are told by `talk`.
pub fn talk_ties(
    st: &mut WorldState,
    or: &WorldOracles,
    a: PersonId,
    b: PersonId,
    m: i64,
) -> Vec<SimEvent> {
    ties_of_talk(st, or, (a, b), m, Lived::WHOLE)
}

/// `talk_ties` of a talk of which only this share was lived: whole points of a tie alone.
fn ties_of_talk(
    st: &mut WorldState,
    or: &WorldOracles,
    (a, b): (PersonId, PersonId),
    m: i64,
    lived: Lived,
) -> Vec<SimEvent> {
    let bases = crate::kin::pair_bases(st, a, b);
    let both = [(a, b), (b, a)];
    let was = both.map(|(x, y)| st.ties.get(x, y).cloned());
    let mut changes = st.ties.talk(a, b, m, &bases, &or.mind.ties);
    if !lived.is_whole() {
        let of = |n: i32| lived.of(i64::from(n)) as i32;
        for ((x, y), was) in both.into_iter().zip(was) {
            let full = |axis| {
                let mine = changes.iter().find(|c| (c.a, c.b, c.axis) == (x, y, axis));
                mine.map_or(0, |c| c.delta)
            };
            let (close, trust) = (full(TieAxis::Close), full(TieAxis::Trust));
            let row = st.ties.0.entry(x).or_default();
            if (of(close), of(trust)) == (0, 0) {
                // Too short to change anything between them.
                match was {
                    Some(t) => row.insert(y, t),
                    None => row.remove(&y),
                };
            } else if let Some(t) = row.get_mut(&y) {
                t.shift(of(close) - close, of(trust) - trust, m);
            }
        }
        st.ties.0.retain(|_, row| !row.is_empty());
        for c in &mut changes {
            c.delta = of(c.delta);
        }
        changes.retain(|c| c.delta != 0);
    }
    st.acquainted.met_again(a, b, m);
    changes
        .into_iter()
        .map(|change| {
            SimEvent::Mind(MindEvent::TieChanged(TieChanged {
                change,
                cause: verb::TALK.to_string(),
            }))
        })
        .collect()
}

/// What a talk of `a` with `b` at minute `m` does, watched or off screen: the ties, then the names, then the
/// news, first of `a`, then of `b`. Need and mood are effects of the act, or `feel_talk` off screen.
pub fn talk(
    st: &mut WorldState,
    or: &WorldOracles,
    a: PersonId,
    b: PersonId,
    m: i64,
) -> Vec<SimEvent> {
    talked(st, or, (a, b), m, Lived::WHOLE)
}

/// \[NEW\] `talk` of which only this share was lived: so much nearer they come, and so much of the news is told.
pub(crate) fn talked(
    st: &mut WorldState,
    or: &WorldOracles,
    (a, b): (PersonId, PersonId),
    m: i64,
    lived: Lived,
) -> Vec<SimEvent> {
    if lived.nothing() {
        return Vec::new();
    }
    let mut out = ties_of_talk(st, or, (a, b), m, lived);
    st.acquainted.acquaint(a, b, m);
    st.acquainted.acquaint(b, a, m);
    for (teller, hearer) in [(a, b), (b, a)] {
        out.extend(tell_news(st, or, teller, hearer, m, lived));
    }
    out
}

/// The rumour rule (s08 3.8) between two who talk. The dice are keyed by the two, the fact and the minute.
/// Whom a controller drives says himself what he says: he hears news here and tells none.
fn tell_news(
    st: &mut WorldState,
    or: &WorldOracles,
    teller: PersonId,
    hearer: PersonId,
    m: i64,
    lived: Lived,
) -> Option<SimEvent> {
    let day_min = st
        .people
        .get(teller)
        .filter(|p| p.control == ControlKind::Npc)
        .and_then(|p| st.sites.get(p.core.site))
        .map(|s| s.day_min())?;
    let bases = crate::kin::pair_bases(st, teller, hearer);
    let tie = |x: PersonId, y: PersonId| {
        let v = |axis| i32::from(st.ties.value(x, y, axis, m, &bases, day_min, &or.mind.ties));
        Tie {
            close: v(TieAxis::Close),
            trust: v(TieAxis::Trust),
            last: None,
        }
    };
    let (ab, ba) = (tie(teller, hearer), tie(hearer, teller));
    let (t, h) = (ActorId::Person(teller), ActorId::Person(hearer));
    let meeting = Meeting {
        teller: t,
        hearer: h,
        teller_ref: PersonRef::actor(t),
        hearer_ref: PersonRef::actor(h),
        tie_ab: Some(&ab),
        tie_ba: Some(&ba),
        talk_share: Some(st.traits(teller).share(Trait::Talk)),
        hearer_salience: None,
    };
    // What the teller has just found at a door he can tell.
    crate::known::looks(st, teller, Instant::at_minute(m));
    let rng = rumor_stream(st.seed, "talk", m);
    // Each piece of news takes its part of the talk.
    let mut cfg = std::borrow::Cow::Borrowed(&or.cfg.rumor);
    if !lived.is_whole() {
        cfg.to_mut().per_meeting = lived.of(cfg.per_meeting as i64) as usize;
    }
    match meet(
        &mut st.knowledge,
        &meeting,
        Instant::at_minute(m),
        rng,
        &cfg,
    ) {
        Ok(_) | Err(KnowledgeError::Dead) => None,
        Err(e) => st.gap("sim.talk.news", format!("{teller:?}:{hearer:?}:{e}")),
    }
}

/// The mood of a talk off screen, by the numbers of the verb, at the minute of the talk. Not logged, as no
/// feeling of an off-screen day is. `last_talk` stays (DECISIONS 60, 66: `pass_off_screen` moves the anchors).
fn feel_talk(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    with: PersonId,
    day: LocalDay,
    m: i64,
) -> Option<SimEvent> {
    let p = st.people.get_mut(pid)?;
    match plan_verb(
        &vkey(verb::TALK),
        &VerbArgs::default(),
        &p.econ,
        SitePrices::normal(Money::ZERO),
        day,
    ) {
        Ok(plan) => {
            let (dp, da) = plan.mood;
            p.mind.feel(
                we_mind::mind::mood::temper(&p.mind.nature),
                m,
                vkey(verb::TALK),
                Some(with),
                i32::from(dp),
                i32::from(da),
                0,
                &or.mind.mood,
            );
            None
        }
        Err(e) => st.gap("sim.talk.mood", format!("{pid:?}:{e}")),
    }
}

/// \[NEW\] The talks of a scene (its host calls it when a person leaves and at the end): each pair that heard
/// each other in words had one talk, at the minute of its last words. The tie rule is the one of every
/// talk; the need to talk of both is met at that minute; the mood of a talk is felt once per person,
/// however many it spoke with, with the one it spoke with last. What was told, and who told his name, is passed on by
/// the knowledge link of the scene, not here.
pub fn conversed(
    st: &mut WorldState,
    or: &WorldOracles,
    pairs: &[(PersonId, PersonId, i64)],
    now: i64,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut last: BTreeMap<PersonId, (i64, PersonId)> = BTreeMap::new();
    for (a, b, m) in pairs.iter().copied() {
        let alive = |p: PersonId| st.people.get(p).is_some_and(|x| x.core.alive);
        if a == b || !alive(a) || !alive(b) {
            continue;
        }
        out.extend(talk_ties(st, or, a, b, m));
        for (x, y) in [(a, b), (b, a)] {
            if let Some(p) = st.people.get_mut(x) {
                p.ext.last_talk = p.ext.last_talk.max(m);
            }
            let e = last.entry(x).or_insert((m, y));
            if m > e.0 {
                *e = (m, y);
            }
        }
    }
    for (who, (_, with)) in last {
        let day = st.clock_of(who).local(Instant::at_minute(now)).day;
        let Some(p) = st.people.get_mut(who) else {
            continue;
        };
        // The mood of the household verb, so that a talk on screen and one of the daily path feel alike.
        let plan = match plan_verb(
            &vkey(verb::TALK),
            &VerbArgs::default(),
            &p.econ,
            SitePrices::normal(Money::ZERO),
            day,
        ) {
            Ok(x) => x,
            Err(e) => {
                out.extend(st.gap("sim.talk.mood", format!("{who:?}:{e}")));
                continue;
            }
        };
        let (dp, da) = (i32::from(plan.mood.0), i32::from(plan.mood.1));
        let (ch, ev) = p.mind.feel(
            we_mind::mind::mood::temper(&p.mind.nature),
            now,
            vkey(verb::TALK),
            Some(with),
            dp,
            da,
            0,
            &or.mind.mood,
        );
        out.push(SimEvent::Mind(MindEvent::MoodChanged(MoodChanged {
            pid: who,
            dp: ch.dp,
            da: ch.da,
            dstress: ch.dstress,
        })));
        out.extend(ev.map(|ev| SimEvent::Mind(MindEvent::Memory(Memory { pid: who, ev }))));
    }
    out
}

/// \[NEW\] \[unverified\] Age from which a grudge breaks out into a quarrel that others must part, years.
const QUARREL_AGE: f64 = 14.0;

/// \[NEW\] Does a grudge between two people at one place break out into a quarrel within the hour of `at`? The one who
/// starts it comes first. The chance grows with his grudge and falls with his fear of the other and his obedience.
pub fn quarrel(
    st: &WorldState,
    or: &WorldOracles,
    a: PersonId,
    b: PersonId,
    at: Instant,
) -> Option<(PersonId, PersonId)> {
    let (cfg, pm) = (&or.mind.agency, at.minute().0);
    let able = |p: PersonId| {
        goes_about(st, p)
            && awake_at(st, p, at)
            && st
                .people
                .get(p)
                .is_some_and(|x| x.ext.woke <= pm && x.core.age_years(at) >= QUARREL_AGE)
    };
    if !able(a) || !able(b) {
        return None;
    }
    let bases = crate::kin::pair_bases(st, a, b);
    [(a, b), (b, a)].into_iter().find(|(x, y)| {
        let Some(day_min) = st
            .people
            .get(*x)
            .and_then(|p| st.sites.get(p.core.site))
            .map(|s| s.day_min())
        else {
            return false;
        };
        let tie = |axis| {
            f64::from(
                st.ties
                    .value(*x, *y, axis, pm, &bases, day_min, &or.mind.ties),
            )
        };
        let grudge = tie(TieAxis::Grudge);
        if grudge < f64::from(cfg.quarrel_grudge) {
            return false;
        }
        let fear = tie(TieAxis::Fear);
        let obeys = st.traits(*x).share(Trait::Obedience);
        let chance = cfg.quarrel_per_h * grudge / 100.0 * (1.0 - fear / 100.0) * (1.5 - obeys);
        det_unit(st.seed, D_QUARREL, (*x, *y, pm.div_euclid(60))) < chance
    })
}

/// Lives the talks of the residents of `site` on the local day `day` that ended at `at`, the boundary
/// the daily pipeline runs at. `watched`: the NPC loop ran the day, and only the hours that passed without a decision
/// (`PlanExt.off`) are lived here. The talks are planned
/// from the state and the day alone, so the result does not depend on how a skip is split, as long as
/// the callers name a day the same way. Nobody talks or is talked to at a minute that lies before the end of what
/// he did on screen (DECISIONS 66), and nobody is talked to by one he cannot stand
/// (`partner_floor`). The need anchors stay as they are (`daily::pass_off_screen` moves them).
pub(crate) fn off_screen_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    watched: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(len) = st.sites.get(site).map(|s| s.local_day.len) else {
        return out;
    };
    let ids: Vec<PersonId> = st
        .residents(site)
        .into_iter()
        .filter(|id| goes_about(st, *id) && conscious(st, *id))
        .collect();
    let (start, end) = day_span(len, at);
    if watched
        && !ids.iter().any(|id| {
            st.people
                .get(*id)
                .is_some_and(|p| p.ext.off.within(start, end) > 0)
        })
    {
        return out;
    }
    // The world may have been created in the middle of its first day.
    let created = st.epoch.origin.minute().0;
    for (m, pid, there) in planned_talks(st, or, &ids, len, day, at) {
        if m < created || !off_screen_at(st, pid, m, watched) {
            continue;
        }
        let there: Vec<PersonId> = there
            .into_iter()
            .filter(|o| off_screen_at(st, *o, m, watched) && !turns_away(st, or, *o, pid, m))
            .collect();
        let view = crate::agents::agent_view(st, or, &there, pid, m);
        let Some(other) = talk_target(&view, &or.mind) else {
            continue;
        };
        out.extend(talk(st, or, pid, other, m));
        out.extend(feel_talk(st, or, pid, other, day, m));
        out.extend(feel_talk(st, or, other, pid, day, m));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, site_b, world};
    use we_contracts::keys::{ControllerId, FactId};
    use we_core::id::SceneId;
    use we_perception::knowledge::refs::target_key;
    use we_perception::knowledge::{Learn, Value};
    use we_perception::RumorConfig;

    /// The first `n` whole local days of site A after the creation of the world, with their ends.
    fn days(st: &WorldState, n: i64) -> Vec<(LocalDay, Instant)> {
        let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
        let until = st.now.saturating_add(Span::minutes(1440 * (n + 1)));
        clock
            .days_between(st.now, until)
            .skip(1)
            .take(n as usize)
            .map(|(d, t)| (LocalDay(d.0 - 1), t))
            .collect()
    }

    /// Site A with two neighbours who never met, nobody dying of age.
    fn two_neighbours(or: &WorldOracles) -> (WorldState, PersonId, PersonId) {
        let (mut st, ids) = world(21, or);
        let (a, b) = (ids[2], ids[3]);
        for (id, p) in st.people.iter_mut() {
            p.core.dies = Instant::MAX;
            if id != a && id != b {
                p.core.site = site_b();
            }
        }
        assert_eq!(st.residents(site_a()).len(), 2);
        assert!(st.ties.get(a, b).is_none() && st.ties.get(b, a).is_none());
        (st, a, b)
    }

    /// Rumour numbers with which the first fact in rank always passes, as it is.
    fn sure_news() -> RumorConfig {
        RumorConfig {
            w_close: 0.0,
            w_importance: 1.0,
            w_novelty: 0.0,
            w_talk: 0.0,
            distort: 0.0,
            ..RumorConfig::default()
        }
    }

    /// `who` learns that the bridge is broken; the key under which others hear it from him.
    fn tell(st: &mut WorldState, who: PersonId) -> FactId {
        let (fact, now) = (FactId::new("town.bridge").expect("key"), st.now);
        let who = ActorId::Person(who);
        st.knowledge
            .learn(
                who,
                Learn::new(fact.clone(), Value::text("broken"), now)
                    .with_conf(0.9)
                    .with_imp(1.0),
            )
            .expect("learnt");
        target_key(&fact, &PersonRef::actor(who)).expect("a key that may be told")
    }

    /// Value and confidence of the first record a person has of a fact.
    fn news(st: &WorldState, who: PersonId, key: &FactId) -> Option<(Value, f64)> {
        let r = st
            .knowledge
            .memory(ActorId::Person(who))?
            .records
            .get(key)?
            .first()?;
        Some((r.value.clone(), r.conf))
    }

    fn live(st: &mut WorldState, or: &WorldOracles, n: i64) -> Vec<SimEvent> {
        let mut out = Vec::new();
        for (day, at) in days(st, n) {
            out.extend(off_screen_day(st, or, site_a(), day, at, false));
        }
        out
    }

    #[test]
    fn two_acquaintances_grow_closer_by_talking() {
        let or = oracles(false);
        let (mut st, a, b) = two_neighbours(&or);
        let close = |st: &WorldState| {
            [(a, b), (b, a)].map(|(x, y)| st.ties.get(x, y).map_or(0, |t| i32::from(t.close)))
        };
        let last_talk = st.people.get(a).expect("a").ext.last_talk;
        for (day, at) in days(&st, 10) {
            let mut want = close(&st);
            for e in off_screen_day(&mut st, &or, site_a(), day, at, false) {
                let SimEvent::Mind(MindEvent::TieChanged(TieChanged { change, cause })) = &e else {
                    panic!("{e:?}")
                };
                assert_eq!(cause, "talk");
                assert!([(a, b), (b, a)].contains(&(change.a, change.b)), "{e:?}");
                if change.axis == TieAxis::Close {
                    want[usize::from(change.a == b)] += change.delta;
                }
            }
            assert_eq!(close(&st), want, "every change is reported");
            assert!(
                st.ties.get(a, b).is_none_or(|t| t.last_m < at.minute().0),
                "the talk was on the day that ended"
            );
        }
        let [x, y] = close(&st);
        assert!(x > 0 && x == y, "{x} {y}");
        assert_eq!(
            st.people.get(a).expect("a").ext.last_talk,
            last_talk,
            "the need anchors are not touched here"
        );
    }

    /// The gap rule of the active path holds: within `talk_gap_min` of a change a talk changes nothing,
    /// whoever of the two starts it.
    #[test]
    fn a_talk_within_the_gap_counts_once() {
        let mut or = oracles(false);
        or.mind.ties.talk_gap_min = 1_000_000;
        let (mut st, a, b) = two_neighbours(&or);
        // close and trust in both directions, of the first talk only
        assert_eq!(live(&mut st, &or, 10).len(), 4);
        let tie = |x, y| st.ties.get(x, y).map(|t| (t.close, t.trust));
        assert_eq!((tie(a, b), tie(b, a)), (Some((2, 1)), Some((2, 1))));
    }

    #[test]
    fn equal_states_live_equal_days_however_the_skip_is_split() {
        let or = oracles(false);
        let mut or = or;
        or.cfg.rumor = sure_news();
        let (mut start, ids) = world(22, &or);
        let key = tell(&mut start, ids[2]);
        let mut whole = start.clone();
        let events = live(&mut whole, &or, 6);
        assert!(!events.is_empty());
        assert!(
            ids[..5]
                .iter()
                .any(|p| *p != ids[2] && news(&whole, *p, &key).is_some()),
            "the news went round"
        );
        let mut again = start.clone();
        assert_eq!(live(&mut again, &or, 6), events);
        let (mut split, mut parts) = (start.clone(), Vec::new());
        for (day, at) in days(&start, 6) {
            split = we_core::canon::from_json_bytes(&split.snapshot().expect("snapshot"))
                .expect("decode");
            parts.extend(off_screen_day(&mut split, &or, site_a(), day, at, false));
        }
        assert_eq!(parts, events);
        assert_eq!(
            split.fingerprint().expect("fp"),
            whole.fingerprint().expect("fp")
        );
    }

    #[test]
    fn the_dead_and_the_held_have_no_contact() {
        let or = oracles(false);
        let away: [(&str, fn(&mut Person)); 4] = [
            ("dead", |p| p.core.alive = false),
            // Dead of age, and the death not settled yet.
            ("died before the day", |p| {
                p.core.dies = Instant::at_minute(10_001)
            }),
            ("held by a scene", |p| p.scene_held = Some(SceneId(1))),
            ("externally driven", |p| {
                p.control = ControlKind::External(ControllerId(1))
            }),
        ];
        for (case, set) in away {
            let (mut st, a, b) = two_neighbours(&or);
            set(st.people.get_mut(b).expect("b"));
            assert_eq!(
                live(&mut st, &or, 10),
                Vec::<SimEvent>::new(),
                "{case}: nobody is left to talk to"
            );
            assert!(
                st.ties.get(a, b).is_none() && st.ties.get(b, a).is_none(),
                "{case}"
            );
        }
    }

    /// DECISIONS 66: a day that began on screen adds only the talks after the last act on screen, and nobody
    /// talks to one who was on screen until the end of the day.
    #[test]
    fn the_hours_lived_on_screen_have_no_second_talks() {
        let mut or = oracles(false);
        // every talk counts, so each one is four tie changes
        or.mind.ties.talk_gap_min = 0;
        let (start, a, b) = two_neighbours(&or);
        let ids = start.residents(site_a());
        let len = start.sites.get(site_a()).expect("site").local_day.len;
        // a day with talks at two minutes, on screen until just after the first of them
        let mut plans = days(&start, 10).into_iter().map(|(day, at)| {
            let planned: Vec<i64> = planned_talks(&start, &or, &ids, len, day, at)
                .into_iter()
                .map(|(m, ..)| m)
                .collect();
            (day, at, planned)
        });
        let (day, at, planned) = plans
            .find(|(_, _, p)| p.first() < p.last())
            .expect("a day with two talks");
        let end = planned[0] + 1;
        let later = planned.iter().filter(|m| **m >= end).count();
        assert!(later > 0 && later < planned.len(), "{planned:?}");
        let run = |until_a: Option<i64>, until_b: Option<i64>| {
            let mut st = start.clone();
            for (pid, m) in [(a, until_a), (b, until_b)] {
                st.people.get_mut(pid).expect("person").ext.onscreen = m.map(Instant::at_minute);
            }
            off_screen_day(&mut st, &or, site_a(), day, at, false).len()
        };
        assert_eq!(run(None, None), 4 * planned.len());
        assert_eq!(run(Some(end), Some(end)), 4 * later);
        assert_eq!(
            run(None, Some(at.minute().0)),
            0,
            "the only neighbour was on screen all day"
        );
        assert_eq!(run(Some(at.minute().0), None), 0);
    }

    /// One rule with the queue (life:WB-12): who is more talkative than the average talks in every free
    /// hour, several times a day, the others when the need asks for it, once or twice.
    #[test]
    fn the_talks_of_a_day_follow_the_choices_of_the_queue() {
        use we_mind::mind::traits::Trait;
        let or = oracles(false);
        let n = 60;
        let (mut quiet, mut talkative) = (0, 0);
        for seed in 23..29 {
            let (mut st, ids) = world(seed, &or);
            let ids = &ids[..5];
            // Under one roof: who lives alone talks to nobody at home.
            for pid in ids {
                st.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(71));
                let now = st.now;
                (st.whereabouts).relocate(ActorId::Person(*pid), PlaceId(71), None, now);
            }
            let mut count = std::collections::BTreeMap::new();
            for (day, at) in days(&st, n) {
                let talks = planned_talks(&st, &or, ids, Span::minutes(1440), day, at);
                assert!(talks.is_sorted());
                for (m, pid, _) in talks {
                    assert_eq!(st.clock_of(pid).local(Instant::at_minute(m)).day, day);
                    *count.entry(pid).or_insert(0u32) += 1;
                }
            }
            for pid in ids {
                let share = st.traits(*pid).share(Trait::Talk);
                let a_day = f64::from(count.get(pid).copied().unwrap_or(0)) / n as f64;
                if share < 0.5 {
                    quiet += 1;
                    assert!(
                        (0.4..=3.0).contains(&a_day),
                        "{pid:?}, share {share}: {a_day} talks a day"
                    );
                } else if share > 0.5 {
                    talkative += 1;
                    // In every free hour, so by the hours his age is awake: 960 minutes of a grown body.
                    let awake = crate::lacks::waking(&st, &or, *pid, st.now).awake_min(1440);
                    assert!(
                        (3.0..=11.5 * f64::from(awake) / 960.0).contains(&a_day),
                        "{pid:?}, share {share}: {a_day} talks a day"
                    );
                }
            }
        }
        assert!(quiet > 0 && talkative > 0, "{quiet} {talkative}");
    }
    /// An off-screen talk does what a watched one does: ties, names, news and the mood of both, at its own minute.
    #[test]
    fn an_off_screen_talk_reaches_both() {
        let mut or = oracles(false);
        or.mind.ties.talk_gap_min = 1_000_000;
        or.cfg.rumor = sure_news();
        let (mut st, a, b) = two_neighbours(&or);
        let key = tell(&mut st, a);
        let (ids, len) = (
            st.residents(site_a()),
            st.site(site_a()).expect("site").local_day.len,
        );
        let planned: BTreeSet<i64> = days(&st, 10)
            .into_iter()
            .flat_map(|(day, at)| planned_talks(&st, &or, &ids, len, day, at))
            .map(|(m, ..)| m)
            .collect();
        let before = [a, b].map(|p| st.person(p).expect("p").ext.last_talk);
        live(&mut st, &or, 10);
        let tie = |x, y| st.ties.get(x, y).map(|t| (t.close, t.trust));
        assert_eq!((tie(a, b), tie(b, a)), (Some((2, 1)), Some((2, 1))));
        assert!(crate::acquaintance::knows(&st, a, b) && crate::acquaintance::knows(&st, b, a));
        let (value, conf) = news(&st, b, &key).expect("he heard it");
        assert!(
            value.same(&Value::text("broken")) && (conf - 0.318_15).abs() < 1e-6,
            "{conf}"
        );
        assert_eq!(news(&st, a, &key), None, "nobody hears his own news");
        for (me, other) in [(a, b), (b, a)] {
            let e = st
                .person(me)
                .expect("me")
                .mind
                .events
                .last()
                .expect("a memory")
                .clone();
            assert_eq!((e.kind.as_str(), e.who), ("talk", Some(other)));
            assert!(
                planned.contains(&e.m),
                "the minute of a talk, not a midnight"
            );
        }
        assert_eq!(
            [a, b].map(|p| st.person(p).expect("p").ext.last_talk),
            before
        );
    }

    #[test]
    fn news_travels_through_a_third_person() {
        let mut or = oracles(false);
        or.cfg.rumor = sure_news();
        let (mut st, ids) = world(21, &or);
        // Strangers to each other: the people of the second site.
        let (a, b, c) = (ids[5], ids[6], ids[7]);
        let key = tell(&mut st, a);
        let m = st.now.minute().0 + 10;
        talk(&mut st, &or, a, b, m);
        assert!((news(&st, b, &key).expect("b heard it").1 - 0.318_15).abs() < 1e-6);
        talk(&mut st, &or, b, c, m + 100);
        assert!((news(&st, c, &key).expect("c heard it").1 - 0.101_219).abs() < 1e-6);
        talk(&mut st, &or, c, a, m + 200);
        assert_eq!(news(&st, a, &key), None, "it is his own");
        // Whom a controller drives hears and tells nothing by himself.
        let (mut st, ids) = world(21, &or);
        let (a, b) = (ids[5], ids[6]);
        let key = tell(&mut st, a);
        st.set_control(a, ControlKind::External(ControllerId(1)))
            .expect("control");
        talk(&mut st, &or, a, b, m);
        assert_eq!(news(&st, b, &key), None);
    }

    #[test]
    fn off_screen_nobody_talks_across_the_town() {
        let or = oracles(false);
        for one_home in [false, true] {
            let (mut st, a, b) = two_neighbours(&or);
            for (id, home) in [
                (a, PlaceId(31)),
                (b, PlaceId(if one_home { 31 } else { 32 })),
            ] {
                let now = st.now;
                st.whereabouts
                    .relocate(ActorId::Person(id), home, None, now);
                let p = st.people.get_mut(id).expect("p");
                p.econ.job = None;
                p.ext.home = Some(home);
            }
            let ids = st.residents(site_a());
            let len = st.site(site_a()).expect("site").local_day.len;
            let talks: Vec<_> = days(&st, 10)
                .into_iter()
                .flat_map(|(day, at)| planned_talks(&st, &or, &ids, len, day, at))
                .collect();
            assert_eq!(!talks.is_empty(), one_home);
            for (_, who, there) in talks {
                assert_eq!(there, [if who == a { b } else { a }]);
            }
        }
    }

    /// On a watched day only the hours that passed without a decision are lived here.
    #[test]
    fn a_watched_day_has_only_the_hours_nobody_decided() {
        let or = oracles(false);
        let (start, a, b) = two_neighbours(&or);
        let len = start.site(site_a()).expect("site").local_day.len;
        let ids = start.residents(site_a());
        let (day, at) = days(&start, 10)
            .into_iter()
            .find(|(day, at)| !planned_talks(&start, &or, &ids, len, *day, *at).is_empty())
            .expect("a day with a talk");
        let whole = off_screen_day(&mut start.clone(), &or, site_a(), day, at, false);
        assert!(!whole.is_empty());
        let mut st = start.clone();
        assert!(off_screen_day(&mut st, &or, site_a(), day, at, true).is_empty());
        let (from, to) = day_span(len, at);
        for id in [a, b] {
            // He acted at the end of the day all the same.
            let p = st.people.get_mut(id).expect("p");
            p.ext.off.add(from, to);
            p.ext.onscreen = Some(at);
        }
        assert_eq!(off_screen_day(&mut st, &or, site_a(), day, at, true), whole);
    }

    /// Whom he struck does not talk to him.
    #[test]
    fn a_grudge_ends_the_talks() {
        let or = oracles(false);
        let (mut st, a, b) = two_neighbours(&or);
        let now = st.now.minute().0;
        st.ties
            .insert(b, a, we_mind::person::ties::Tie::new(-10, 0, now));
        for (axis, by) in [(TieAxis::Grudge, 15), (TieAxis::Fear, 10)] {
            st.ties.shift_scale(
                b,
                a,
                axis,
                by,
                now,
                &we_mind::person::ties::NoBases,
                1440,
                &or.mind.ties,
            );
        }
        assert!(crate::agents::regard(&st, &or, b, a, now)
            .is_some_and(|v| v < or.mind.agency.partner_floor));
        assert_eq!(live(&mut st, &or, 2), Vec::<SimEvent>::new());
    }

    #[test]
    fn who_can_be_talked_to() {
        let or = oracles(false);
        let (mut st, a, b) = two_neighbours(&or);
        let (now, here) = (st.now, PlaceId(31));
        assert_eq!(
            can_talk(&st, &or, a, b, now),
            Ok(()),
            "a site without places is one place"
        );
        for id in [a, b] {
            st.whereabouts
                .relocate(ActorId::Person(id), here, None, now);
        }
        assert_eq!(
            (
                can_talk(&st, &or, a, b, now),
                partners(&st, &or, &[a, b], a, now.minute().0)
            ),
            (Ok(()), vec![b])
        );
        let start = st.clone();
        let away = Err(RefusalCode::TargetAway);

        st.whereabouts
            .relocate(ActorId::Person(b), PlaceId(32), None, now);
        assert_eq!(can_talk(&st, &or, a, b, now), away);

        let mut st = start.clone();
        st.marks.set_hidden(ActorId::Person(b), None, true);
        st.marks.hidden_since.insert(ActorId::Person(b), now);
        assert_eq!(
            (can_talk(&st, &or, a, b, now), can_talk(&st, &or, b, a, now)),
            (away, Ok(()))
        );

        let mut st = start.clone();
        let ctx = st.step_ctx(b, now);
        st.people
            .get_mut(b)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .fall_asleep(Some(60.0), None, &ctx, &mut Vec::new());
        let later = |m: i64| now.saturating_add(Span::minutes(m));
        assert_eq!(
            (
                can_talk(&st, &or, a, b, now),
                can_talk(&st, &or, a, b, later(30)),
                can_talk(&st, &or, a, b, later(60))
            ),
            (
                Err(RefusalCode::TargetAsleep),
                Err(RefusalCode::TargetAsleep),
                Ok(())
            )
        );

        let mut st = start.clone();
        st.people
            .get_mut(b)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .vit
            .loc_cause = Some(we_body::types::LocCause::Alcohol);
        assert_eq!(
            (can_talk(&st, &or, a, b, now), conscious(&st, b)),
            (Err(RefusalCode::TargetAsleep), false)
        );

        st.people.get_mut(b).expect("b").core.alive = false;
        assert_eq!(
            can_talk(&st, &or, a, b, now),
            Err(RefusalCode::TargetUnknown)
        );
    }

    /// The pairs that spoke in a scene had one talk each; the need of both is met, and the mood felt once.
    #[test]
    fn a_scene_talk_is_one_talk() {
        let or = oracles(false);
        let (mut st, a, b) = two_neighbours(&or);
        let m = st.now.minute().0 + 600;
        for id in [a, b] {
            st.people.get_mut(id).expect("p").ext.last_talk = m - 600;
        }
        let talked =
            |st: &WorldState, m: i64| crate::agents::agent_view(st, &or, &[], a, m).talk_min;
        assert_eq!(talked(&st, m), Some(600));
        let both = |st: &WorldState| {
            [(a, b), (b, a)].map(|(x, y)| st.ties.get(x, y).map(|t| (t.close, t.trust)))
        };
        let rows = conversed(&mut st, &or, &[(a, b, m)], m);
        assert_eq!(
            rows.iter()
                .filter(|e| matches!(e, SimEvent::Mind(MindEvent::TieChanged(_))))
                .count(),
            4
        );
        assert_eq!(both(&st), [Some((2, 1)); 2]);
        assert_eq!(talked(&st, m), Some(0));
        for (me, other) in [(a, b), (b, a)] {
            let p = st.person(me).expect("me");
            assert_eq!(p.ext.last_talk, m);
            let of: Vec<_> = p
                .mind
                .events
                .iter()
                .filter(|e| e.kind.as_str() == "talk")
                .map(|e| (e.who, e.weight))
                .collect();
            assert_eq!(of, [(Some(other), 1)]);
        }
        // They are of one household and know each other by that; the talk itself introduces nobody.
        assert_eq!(
            (st.acquainted.last_met(a, b), st.acquainted.last_met(b, a)),
            (None, None),
            "words are no introduction"
        );
        conversed(&mut st, &or, &[(a, b, m + 30)], m + 30);
        assert_eq!(
            (both(&st), st.person(a).expect("a").ext.last_talk),
            ([Some((2, 1)); 2], m + 30)
        );
        st.people.get_mut(b).expect("b").core.alive = false;
        assert!(conversed(&mut st, &or, &[(a, b, m + 200), (a, a, m + 200)], m + 200).is_empty());
    }

    #[test]
    fn a_grudge_breaks_out() {
        let mut or = oracles(false);
        or.mind.agency.quarrel_per_h = 1.0;
        let (start, a, b) = two_neighbours(&or);
        let now = start.now.minute().0;
        let with = |grudge: i32| {
            let mut st = start.clone();
            for _ in 0..grudge / 10 {
                st.ties.shift_scale(
                    a,
                    b,
                    TieAxis::Grudge,
                    10,
                    now,
                    &we_mind::person::ties::NoBases,
                    1440,
                    &oracles(false).mind.ties,
                );
            }
            st
        };
        let starts = |st: &WorldState, or: &WorldOracles| -> Vec<(PersonId, PersonId)> {
            (0..24)
                .filter_map(|h| quarrel(st, or, b, a, Instant::at_minute(now + 60 * h)))
                .collect()
        };
        let st = with(100);
        let found = starts(&st, &or);
        assert!(
            !found.is_empty() && found.iter().all(|x| *x == (a, b)),
            "{found:?}"
        );
        assert!(starts(&with(10), &or).is_empty(), "under the least grudge");
        or.mind.agency.quarrel_per_h = 0.0;
        assert!(starts(&st, &or).is_empty());
        or.mind.agency.quarrel_per_h = 1.0;
        let mut child = st.clone();
        child.people.get_mut(b).expect("b").core.born =
            Instant::at_minute(now).saturating_add(Span::std_days(-3000));
        assert!(
            starts(&child, &or).is_empty(),
            "children are parted by others"
        );
    }
}
