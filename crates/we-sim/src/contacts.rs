//! Off-screen contact \[NEW\] (life:WB-12): the talks of a day nobody simulated in detail, by the
//! rules of the active path. When somebody talks and to whom is the choice of the NPC queue
//! (`agents::agent_view`, we-mind `best_roles` and `talk_target`), and what a talk does is the talk
//! rule of ties (s07 ties, w1 3.13).
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, WorldState};
use we_core::id::{PersonId, SiteId};
use we_core::time::{Instant, LocalDay};
use we_core::units::Money;
use we_mind::agency::choose::{best_roles, talk_target, AgentView, WAKING_DAY};
use we_mind::agency::schedule::Role;
use we_mind::events::{MindEvent, TieChanged};
use we_mind::person::verbs::{plan_verb, verb, vkey, VerbArgs};

/// Whether a person goes about its own daily life: alive, with a body, driven by the NPC loop, and not a
/// soldier in a squad, a prisoner or in the cast of a scene. On an Active site these are the
/// `agents::actors`; off screen they are the ones who talk and are talked to.
pub(crate) fn goes_about(st: &WorldState, pid: PersonId) -> bool {
    st.people.get(pid).is_some_and(|p| p.core.alive && p.control == ControlKind::Npc && p.body.is_some() && p.ext.squad.is_none() && p.scene_held.is_none()) && !crate::law::in_custody(st, pid)
}

/// Whether a person was born and not yet dead at minute `m`: the day is lived in one piece, so the
/// `alive` flag alone would let a person talk before its birth, or after a death nobody has settled yet.
fn lives_at(st: &WorldState, pid: PersonId, m: i64) -> bool {
    let t = Instant::at_minute(m);
    st.people.get(pid).is_some_and(|p| p.core.born <= t && t < p.core.dies)
}

/// Whether minute `m` is one the person can spend off screen: it lives (`lives_at`), and what it did on screen
/// ended by then. A site that leaves the focus in the middle of a day has lived the hours before already.
fn off_screen_at(st: &WorldState, pid: PersonId, m: i64) -> bool {
    lives_at(st, pid, m) && st.people.get(pid).is_some_and(|p| p.ext.onscreen.is_none_or(|end| end <= Instant::at_minute(m)))
}

/// The minutes in `[start, end)`, one local day, at which a person starts a talk: the choices of the NPC
/// queue (`best_roles`: windows of the day, needs, traits, mood) one after the other, each lasting as long
/// as its verb. A choice that only counts minutes of a need would miss the free hours, in which a talkative
/// person talks again and again. The person eats, washes and sleeps when it wants to (off screen it is fed);
/// rent and fear are not its business here. The walk begins a day earlier, at the midnight after a normal
/// waking day (`WAKING_DAY`) with every other need met, so that the day does not depend on what was simulated
/// before it, and a night shift needs no special case. The sleep pressure is the time awake of the walk, not
/// the one the body has now.
fn talk_minutes(st: &WorldState, or: &WorldOracles, pid: PersonId, ids: &[PersonId], day: LocalDay, (start, end): (i64, i64)) -> Vec<i64> {
    let mut out = Vec::new();
    let Some(p) = st.people.get(pid) else { return out };
    // Whom it talks to is decided at the talk; here it only matters that there is somebody.
    let Some(other) = ids.iter().copied().find(|o| *o != pid) else { return out };
    let len = end - start;
    let clock = st.clock_of(pid);
    let noon = |from: i64| crate::agents::agent_view(st, or, &[other], pid, from + len / 2);
    let (eve, today) = (noon(start - len), noon(start));
    let mut t = start - len;
    let (mut ate, mut drank, mut woke, mut washed, mut talked) = (t, t, t - i64::from(WAKING_DAY), t, t);
    let mut last = None;
    while t < end {
        let since = |m: i64| Some((t - m).clamp(0, i64::from(u32::MAX)) as u32);
        let base = if t < start { &eve } else { &today };
        let view = AgentView { pm: t, last, food_min: since(ate), drink_min: since(drank), awake_min: since(woke), sleep_pressure_min: None, wash_min: since(washed), talk_min: since(talked), rent_overdue_min: None, fear: 0.0, ..base.clone() };
        let minute = clock.local(Instant::at_minute(t)).minute;
        let role = best_roles(&view, minute, &or.mind).into_iter().map(|(r, _)| r).find(|r| !matches!(r, Role::Housing | Role::Flee)).unwrap_or(Role::Rest);
        // The key of each of these roles is its verb.
        let slot = plan_verb(&vkey(role.key()), &VerbArgs::default(), &p.econ, Money::ZERO, day).map_or(0, |plan| plan.minutes).max(or.mind.agency.min_minutes);
        match role {
            Role::Eat => ate = t,
            Role::Drink => drank = t,
            Role::Wash => washed = t,
            Role::Sleep => woke = t + i64::from(slot),
            Role::Talk => {
                talked = t;
                if t >= start {
                    out.push(t);
                }
            }
            Role::Work | Role::Rest | Role::Housing | Role::Flee => {}
        }
        last = Some(role);
        t += i64::from(slot.max(1));
    }
    out
}

/// The talks `ids` start on the local day `day` that ends at `at`, in (minute, person) order.
fn planned_talks(st: &WorldState, or: &WorldOracles, ids: &[PersonId], day_min: u32, day: LocalDay, at: Instant) -> Vec<(i64, PersonId)> {
    let end = at.minute().0;
    let start = end.saturating_sub(i64::from(day_min.max(1)));
    let mut out: Vec<(i64, PersonId)> = ids.iter().flat_map(|pid| talk_minutes(st, or, *pid, ids, day, (start, end)).into_iter().map(|m| (m, *pid))).collect();
    out.sort();
    out
}

/// The talk rule of ties for one talk of `a` with `b` at minute `m` (w1 3.13): both sides shift unless
/// the tie changed less than `talk_gap_min` ago; kin start from their kin base, not from 0 (w1 3.18).
/// The one talk rule, for the talk acts of the active path (`action`) too.
pub(crate) fn talk(st: &mut WorldState, or: &WorldOracles, a: PersonId, b: PersonId, m: i64) -> Vec<SimEvent> {
    let bases = crate::kin::pair_bases(st, a, b);
    let changes = st.ties.talk(a, b, m, &bases, &or.mind.ties);
    changes.into_iter().map(|change| SimEvent::Mind(MindEvent::TieChanged(TieChanged { change, cause: verb::TALK.to_string() }))).collect()
}

/// Lives the talks of the residents of `site` on the local day `day` that ended at `at`, the boundary
/// the daily pipeline runs at. The caller decides that the day was off screen. The talks are planned
/// from the state and the day alone, so the result does not depend on how a skip is split, as long as
/// the callers name a day the same way. Nobody talks or is talked to at a minute that lies before the end of what
/// he did on screen (DECISIONS 66). The need anchors stay as they are (`daily::pass_off_screen` moves them).
pub(crate) fn off_screen_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(day_min) = st.sites.get(site).map(|s| s.day_min) else { return out };
    let ids: Vec<PersonId> = st.residents(site).into_iter().filter(|id| goes_about(st, *id)).collect();
    // The world may have been created in the middle of its first day.
    let created = st.epoch.origin.minute().0;
    for (m, pid) in planned_talks(st, or, &ids, day_min, day, at) {
        if m < created || !off_screen_at(st, pid, m) {
            continue;
        }
        let there: Vec<PersonId> = ids.iter().copied().filter(|o| off_screen_at(st, *o, m)).collect();
        let view = crate::agents::agent_view(st, or, &there, pid, m);
        if let Some(other) = talk_target(&view, &or.mind) {
            out.extend(talk(st, or, pid, other, m));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Person;
    use crate::tests::{oracles, site_a, site_b, world};
    use we_contracts::keys::ControllerId;
    use we_core::id::SceneId;
    use we_core::time::Span;
    use we_mind::person::ties::TieAxis;

    /// The first `n` whole local days of site A after the creation of the world, with their ends.
    fn days(st: &WorldState, n: i64) -> Vec<(LocalDay, Instant)> {
        let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
        let until = st.now.saturating_add(Span::minutes(1440 * (n + 1)));
        clock.days_between(st.now, until).skip(1).take(n as usize).map(|(d, t)| (LocalDay(d.0 - 1), t)).collect()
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

    fn live(st: &mut WorldState, or: &WorldOracles, n: i64) -> Vec<SimEvent> {
        let mut out = Vec::new();
        for (day, at) in days(st, n) {
            out.extend(off_screen_day(st, or, site_a(), day, at));
        }
        out
    }

    #[test]
    fn two_acquaintances_grow_closer_by_talking() {
        let or = oracles(false);
        let (mut st, a, b) = two_neighbours(&or);
        let close = |st: &WorldState| [(a, b), (b, a)].map(|(x, y)| st.ties.get(x, y).map_or(0, |t| i32::from(t.close)));
        let last_talk = st.people.get(a).expect("a").ext.last_talk;
        for (day, at) in days(&st, 10) {
            let mut want = close(&st);
            for e in off_screen_day(&mut st, &or, site_a(), day, at) {
                let SimEvent::Mind(MindEvent::TieChanged(TieChanged { change, cause })) = &e else { panic!("{e:?}") };
                assert_eq!(cause, "talk");
                assert!([(a, b), (b, a)].contains(&(change.a, change.b)), "{e:?}");
                if change.axis == TieAxis::Close {
                    want[usize::from(change.a == b)] += change.delta;
                }
            }
            assert_eq!(close(&st), want, "every change is reported");
            assert!(st.ties.get(a, b).is_none_or(|t| t.last_m < at.minute().0), "the talk was on the day that ended");
        }
        let [x, y] = close(&st);
        assert!(x > 0 && x == y, "{x} {y}");
        assert_eq!(st.people.get(a).expect("a").ext.last_talk, last_talk, "the need anchors are not touched here");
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
        let (start, _) = world(22, &or);
        let mut whole = start.clone();
        let events = live(&mut whole, &or, 6);
        assert!(!events.is_empty());
        let mut again = start.clone();
        assert_eq!(live(&mut again, &or, 6), events);
        let (mut split, mut parts) = (start.clone(), Vec::new());
        for (day, at) in days(&start, 6) {
            split = we_core::canon::from_json_bytes(&split.snapshot().expect("snapshot")).expect("decode");
            parts.extend(off_screen_day(&mut split, &or, site_a(), day, at));
        }
        assert_eq!(parts, events);
        assert_eq!(split.fingerprint().expect("fp"), whole.fingerprint().expect("fp"));
    }

    #[test]
    fn the_dead_and_the_held_have_no_contact() {
        let or = oracles(false);
        let away: [(&str, fn(&mut Person)); 4] = [
            ("dead", |p| p.core.alive = false),
            // Dead of age, and the death not settled yet.
            ("died before the day", |p| p.core.dies = Instant::at_minute(10_001)),
            ("held by a scene", |p| p.scene_held = Some(SceneId(1))),
            ("externally driven", |p| p.control = ControlKind::External(ControllerId(1))),
        ];
        for (case, set) in away {
            let (mut st, a, b) = two_neighbours(&or);
            set(st.people.get_mut(b).expect("b"));
            assert_eq!(live(&mut st, &or, 10), Vec::<SimEvent>::new(), "{case}: nobody is left to talk to");
            assert!(st.ties.get(a, b).is_none() && st.ties.get(b, a).is_none(), "{case}");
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
        let day_min = start.sites.get(site_a()).expect("site").day_min;
        // a day with talks at two minutes, on screen until just after the first of them
        let mut plans = days(&start, 10).into_iter().map(|(day, at)| {
            let planned: Vec<i64> = planned_talks(&start, &or, &ids, day_min, day, at).into_iter().map(|(m, _)| m).collect();
            (day, at, planned)
        });
        let (day, at, planned) = plans.find(|(_, _, p)| p.first() < p.last()).expect("a day with two talks");
        let end = planned[0] + 1;
        let later = planned.iter().filter(|m| **m >= end).count();
        assert!(later > 0 && later < planned.len(), "{planned:?}");
        let run = |until_a: Option<i64>, until_b: Option<i64>| {
            let mut st = start.clone();
            for (pid, m) in [(a, until_a), (b, until_b)] {
                st.people.get_mut(pid).expect("person").ext.onscreen = m.map(Instant::at_minute);
            }
            off_screen_day(&mut st, &or, site_a(), day, at).len()
        };
        assert_eq!(run(None, None), 4 * planned.len());
        assert_eq!(run(Some(end), Some(end)), 4 * later);
        assert_eq!(run(None, Some(at.minute().0)), 0, "the only neighbour was on screen all day");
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
            let (st, ids) = world(seed, &or);
            let ids = &ids[..5];
            let mut count = std::collections::BTreeMap::new();
            for (day, at) in days(&st, n) {
                let talks = planned_talks(&st, &or, ids, 1440, day, at);
                assert!(talks.is_sorted());
                for (m, pid) in talks {
                    assert_eq!(st.clock_of(pid).local(Instant::at_minute(m)).day, day);
                    *count.entry(pid).or_insert(0u32) += 1;
                }
            }
            for pid in ids {
                let share = we_mind::traits_of(st.seed, *pid).share(Trait::Talk);
                let a_day = f64::from(count.get(pid).copied().unwrap_or(0)) / n as f64;
                if share < 0.5 {
                    quiet += 1;
                    assert!((0.4..=3.0).contains(&a_day), "{pid:?}, share {share}: {a_day} talks a day");
                } else if share > 0.5 {
                    talkative += 1;
                    assert!((3.0..=11.5).contains(&a_day), "{pid:?}, share {share}: {a_day} talks a day");
                }
            }
        }
        assert!(quiet > 0 && talkative > 0, "{quiet} {talkative}");
    }
}
