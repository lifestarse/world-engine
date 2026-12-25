//! Off-screen contact \[NEW\] (life:WB-12): the talks of a day nobody simulated in detail, by the
//! rules of the active path. Who talks and to whom is the choice of the NPC queue
//! (`agents::agent_view`, we-mind `talk_target`), how often follows the social need (s07 8.3,
//! `social_limit`), and what a talk does is the talk rule of ties (s07 ties, w1 3.13).
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, WorldState};
use we_core::id::{PersonId, SiteId};
use we_core::rng::Domain;
use we_core::time::{Instant, LocalDay};
use we_mind::agency::choose::{social_limit, talk_target};
use we_mind::agency::schedule::{wake, DAY, SLEEP_MIN};
use we_mind::events::{MindEvent, TieChanged};
use we_mind::person::verbs::verb;

/// Number and minutes of the off-screen talks, keyed by person and local day.
pub const D_CONTACT: Domain = Domain("sim.contact");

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

/// Talks of one day: waking minutes over the social limit; the fraction left over is one more talk
/// with that probability (`u` is the keyed draw).
fn talks_of_day(u: f64, waking: i64, limit: u32) -> i64 {
    let n = waking as f64 / f64::from(limit.max(1));
    n.floor() as i64 + i64::from(u < n.fract())
}

/// The talks `ids` start on the local day `day` that ends at `at`, in (minute, person) order: the
/// waking hours of a person (its `schedule::wake`, by its shift) are cut into as many equal parts as
/// it has talks, one talk at a keyed minute of each.
fn planned_talks(st: &WorldState, ids: &[PersonId], day_min: u32, day: LocalDay, at: Instant) -> Vec<(i64, PersonId)> {
    let len = i64::from(day_min.max(1));
    let local = |std: i32| i64::from(std) * len / i64::from(DAY);
    let waking = local(DAY - SLEEP_MIN);
    let start = at.minute().0.saturating_sub(len);
    let root = crate::det::stream(st.seed, D_CONTACT);
    let mut out = Vec::new();
    for pid in ids {
        let Some(p) = st.people.get(*pid) else { continue };
        let shift = p.econ.job.as_ref().filter(|j| j.employed()).and_then(|j| j.shift.as_ref()).map(|s| s.to_std(day_min));
        let key = root.sub((*pid, day));
        let n = talks_of_day(key.unit("count"), waking, social_limit(Some(we_mind::traits_of(st.seed, *pid))));
        for k in 0..n {
            let awake = ((k as f64 + key.unit(("minute", k))) * waking as f64 / n as f64) as i64;
            out.push((start.saturating_add((local(wake(shift)) + awake).rem_euclid(len)), *pid));
        }
    }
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
/// the daily pipeline runs at. The caller decides that the day was off screen. Every draw is keyed by
/// person and day, so the result does not depend on how a skip is split, as long as the callers
/// name a day the same way. The need anchors stay as they are (`daily::pass_off_screen` moves them).
pub(crate) fn off_screen_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(day_min) = st.sites.get(site).map(|s| s.day_min) else { return out };
    let ids: Vec<PersonId> = st.residents(site).into_iter().filter(|id| goes_about(st, *id)).collect();
    // The world may have been created in the middle of its first day.
    let created = st.epoch.origin.minute().0;
    for (m, pid) in planned_talks(st, &ids, day_min, day, at) {
        if m < created || !lives_at(st, pid, m) {
            continue;
        }
        let living: Vec<PersonId> = ids.iter().copied().filter(|o| lives_at(st, *o, m)).collect();
        let view = crate::agents::agent_view(st, or, &living, pid, m);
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
            split = WorldState::restore(&split.snapshot().expect("snapshot")).expect("restore");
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

    #[test]
    fn the_talk_count_follows_the_trait() {
        let or = oracles(false);
        let (st, ids) = world(23, &or);
        let ids = &ids[..5];
        let n = 400;
        let mut count = std::collections::BTreeMap::new();
        for (day, at) in days(&st, n) {
            let talks = planned_talks(&st, ids, 1440, day, at);
            assert!(talks.is_sorted());
            for (m, pid) in talks {
                let lt = st.clock_of(pid).local(Instant::at_minute(m));
                assert_eq!(lt.day, day);
                if pid == ids[4] {
                    assert!((420..1320).contains(&lt.minute), "a child without a shift talks from 7 to 22: {lt:?}");
                }
                *count.entry(pid).or_insert(0u32) += 1;
            }
        }
        for pid in ids {
            let limit = social_limit(Some(we_mind::traits_of(st.seed, *pid)));
            let want = n as f64 * 900.0 / f64::from(limit);
            let got = f64::from(count.get(pid).copied().unwrap_or(0));
            assert!((got / want - 1.0).abs() < 0.15, "{pid:?}: {got} talks, limit {limit} asks for {want}");
        }
        // 1.875 and 0.625 talks a day at the ends of the trait
        assert_eq!([0.0, 0.874, 0.876].map(|u| talks_of_day(u, 900, 480)), [2, 2, 1]);
        assert_eq!([0.0, 0.624, 0.626].map(|u| talks_of_day(u, 900, 1440)), [1, 1, 0]);
    }
}
