//! Tests of where people flee to and return to when their home stands, burns, is in ruins or is lost.

use super::*;
use crate::tests::{housed, oracles, req, site_a, world};
use std::sync::Arc;
use we_contracts::effect::Location;
use we_core::time::LocalDay;

const STREET: PlaceId = PlaceId(80);
/// Minutes of every walk of `OneStreet`.
const WALK: u32 = 5;

/// The roads of a one-street site: every other place is a building with its door on `STREET`.
struct OneStreet;
impl crate::oracles::RoadOracle for OneStreet {
    fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &WalkPace) -> Option<f64> {
        Some(f64::from(WALK))
    }
    fn nearest_outdoor(&self, _: PersonId, _: SiteId, from: PlaceId) -> Option<PlaceId> {
        (from != STREET).then_some(STREET)
    }
}

fn street_oracles() -> WorldOracles {
    let mut or = oracles(false);
    or.roads = Some(Arc::new(OneStreet));
    or
}

fn put(st: &mut WorldState, or: &WorldOracles, pid: PersonId, place: PlaceId) {
    let now = st.now;
    apply_effects(
        st,
        or,
        &[Effect::Move {
            who: ActorId::Person(pid),
            to: Location { place, pos: None },
        }],
        None,
        now,
    )
    .expect("move");
}

/// A world with one home place per address at site a and everybody of the site on the street.
fn on_the_street(seed: u64, or: &WorldOracles) -> (WorldState, Vec<PersonId>) {
    let (mut st, mut ids) = world(seed, or);
    // the household of the head (first), in creation order
    ids.retain(|p| st.people.get(*p).is_some_and(|p| p.core.site == site_a()));
    let addr = |st: &WorldState, p: PersonId| {
        st.people
            .get(p)
            .and_then(|p| p.ext.address)
            .expect("address")
    };
    let mut addrs: Vec<_> = ids.iter().map(|p| addr(&st, *p)).collect();
    addrs.sort();
    addrs.dedup();
    for pid in &ids {
        let n = addrs.binary_search(&addr(&st, *pid)).expect("listed") as u64;
        st.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(900 + n));
        put(&mut st, or, *pid, STREET);
    }
    // The facts of the ground, so that a fire can reach the homes; the homes set above stay.
    housed(&mut st, site_a());
    (st, ids)
}

fn today(st: &WorldState) -> LocalDay {
    st.sites
        .get(site_a())
        .expect("site")
        .clock(st.epoch)
        .local(st.now)
        .day
}

fn home(st: &WorldState, pid: PersonId) -> PlaceId {
    st.people.get(pid).and_then(|p| p.ext.home).expect("home")
}

fn here(st: &WorldState, pid: PersonId) -> Option<PlaceId> {
    st.whereabouts.bound_for(ActorId::Person(pid))
}

/// Review pass 1: a home the hazard ledger has in ruins or on fire is no place to flee to.
#[test]
fn nobody_flees_into_a_ruined_or_burning_home() {
    let or = oracles(false);
    let (mut st, ids) = on_the_street(29, &or);
    // the head lives alone at its address
    let me = ids[0];
    let (h, now, day) = (home(&st, me), st.now, today(&st));
    assert_eq!(flee_target(&st, &or, me, now), Some(h), "an intact home");
    let damage = |level: u8| hz::PlaceDamage {
        level,
        cause: hz::HazardCause::Quake,
        day: day.0,
    };
    let set = |st: &mut WorldState, level: u8| {
        st.sites
            .get_mut(site_a())
            .expect("site")
            .hazards
            .damage
            .insert(h, damage(level))
    };
    set(&mut st, hz::DISPLACE_LEVEL - 1);
    assert_eq!(
        flee_target(&st, &or, me, now),
        Some(h),
        "damaged but habitable"
    );
    set(&mut st, 4);
    assert_eq!(flee_target(&st, &or, me, now), None, "collapsed");
    let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, FLEE), Some(now));
    assert!(!out.done);
    assert_eq!(
        out.verdict.code.as_ref().map(|c| c.as_str()),
        Some(RefusalCode::PlaceUnknown.code())
    );
    assert_eq!(here(&st, me), Some(STREET), "stays in the open");
    // on fire for ten more minutes
    let until = st
        .sites
        .get(site_a())
        .expect("site")
        .ledger_minute(st.epoch, now)
        + 10;
    let ledger = &mut st.sites.get_mut(site_a()).expect("site").hazards;
    ledger.damage.clear();
    ledger.burning.insert(
        h,
        hz::BurningPlace {
            fuel: we_hazards::physics::sky::Fuel::Timber,
            moisture_pct: 10.0,
            day: day.0,
            until,
        },
    );
    assert_eq!(flee_target(&st, &or, me, now), None, "burning");
    assert_eq!(
        flee_target(&st, &or, me, now.saturating_add(Span::minutes(11))),
        Some(h),
        "the fire is out"
    );
}

/// Review pass 1: a household fire changes the address at once but `ext.home` only when the place
/// graph is rebuilt; until then the survivors do not run into the burnt house.
#[test]
fn nobody_flees_into_the_house_that_burnt_in_the_daily_pass() {
    let or = oracles(false);
    let (mut st, ids) = on_the_street(43, &or);
    let (now, day) = (st.now, today(&st));
    crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(day.0 - 1), now, 1.0);
    let alive: Vec<PersonId> = ids
        .into_iter()
        .filter(|p| st.people.get(*p).is_some_and(|p| p.core.alive))
        .collect();
    assert!(!alive.is_empty());
    for me in &alive {
        assert_eq!(
            flee_target(&st, &or, *me, now),
            None,
            "{me:?}: every house of the site burnt"
        );
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(*me, FLEE), Some(now));
        assert!(!out.done);
        assert_eq!(here(&st, *me), Some(STREET));
    }
}

/// Review pass 2: `Hazards` runs before `Vital` in the daily pass, so a child can be born at the
/// midnight its mother's house burnt. It gets her new address and the burnt place as its home,
/// and must not make that place a shelter for itself or for the people it lives with.
#[test]
fn a_child_born_at_the_midnight_of_the_fire_makes_the_burnt_house_no_shelter() {
    use we_contracts::scales::Sex;
    let or = street_oracles();
    let (mut base, ids) = on_the_street(43, &or);
    let (father, mother) = (ids[0], ids[1]);
    for (pid, sex, rel, head) in [
        (father, Sex::Male, crate::state::Relation::Head, None),
        (
            mother,
            Sex::Female,
            crate::state::Relation::Wife,
            Some(father),
        ),
    ] {
        let core = &mut base.people.get_mut(pid).expect("p").core;
        (core.sex, core.relation, core.head) = (Some(sex), Some(rel), head);
    }
    let (now, from, burnt) = (base.now, today(&base).0, home(&base, mother));
    // The child is due at this midnight.
    base.people.get_mut(mother).expect("mother").ext.maternity =
        Some(crate::state::Maternity::Pregnant {
            father,
            conceived: now.saturating_add(Span::std_days(-280)),
            due: now,
        });
    // a day on which both parents survive the fire
    let mut st = (from..from + 1000)
        .find_map(|d| {
            let mut st = base.clone();
            crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(d), now, 1.0);
            [father, mother]
                .iter()
                .all(|p| st.people.get(*p).is_some_and(|p| p.core.alive))
                .then_some(st)
        })
        .expect("a fire both survive");
    assert_eq!(
        (home(&st, mother), way_home(&st, mother, now)),
        (burnt, None),
        "every house of the site burnt"
    );
    let ev = crate::vital::births(&mut st, &or, site_a(), now);
    let child = ev
        .iter()
        .find_map(|e| match e {
            SimEvent::PersonBorn { who, mother: m, .. } if *m == mother => Some(*who),
            _ => None,
        })
        .expect("a birth");
    let address = |p: PersonId| st.people.get(p).and_then(|p| p.ext.address);
    assert!(
        address(child).is_some() && address(child) == address(mother),
        "the child lives at the new address"
    );
    for pid in [mother, child] {
        put(&mut st, &or, pid, STREET);
        assert_eq!(
            (flee_target(&st, &or, pid, now), way_home(&st, pid, now)),
            (None, None),
            "{pid:?} on the street"
        );
        put(&mut st, &or, pid, burnt);
        assert_eq!(
            (flee_target(&st, &or, pid, now), way_home(&st, pid, now)),
            (Some(STREET), None),
            "{pid:?} in the burnt house"
        );
    }
    // the rebuilt graph names the place of the new address: the loss stands in nobody's way
    let new = PlaceId(950);
    for pid in [mother, child] {
        st.people.get_mut(pid).expect("p").ext.home = Some(new);
        assert_eq!(way_home(&st, pid, now), Some(new), "{pid:?}");
    }
}

/// Review pass 1: only the lost place is refused, not any home for a day. The place graph may be
/// rebuilt at the very minute of the fire: the new home gives shelter from then on.
#[test]
fn the_new_home_is_a_shelter_as_soon_as_the_graph_names_it() {
    let or = street_oracles();
    let (mut st, ids) = on_the_street(43, &or);
    let (now, day) = (st.now, today(&st));
    crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(day.0 - 1), now, 1.0);
    let me = ids
        .into_iter()
        .find(|p| st.people.get(*p).is_some_and(|p| p.core.alive))
        .expect("a survivor");
    let (old, new) = (home(&st, me), PlaceId(950));
    put(&mut st, &or, me, old);
    assert_eq!(
        flee_target(&st, &or, me, now),
        Some(STREET),
        "out of the burnt house"
    );
    // the rebuilt graph names the place of the new address
    st.people.get_mut(me).expect("me").ext.home = Some(new);
    assert_eq!(flee_target(&st, &or, me, now), Some(new));
    put(&mut st, &or, me, new);
    assert_eq!(
        flee_target(&st, &or, me, now),
        None,
        "nobody runs out of the intact new home"
    );
}

/// Review pass 1: who never had a home place stays where it is, also when the street is near.
#[test]
fn nobody_without_a_home_place_runs_into_the_street() {
    let or = street_oracles();
    let (mut st, ids) = on_the_street(29, &or);
    // the head lives alone at its address: nobody else's home is its shelter
    let me = ids[0];
    let (h, now, day) = (home(&st, me), st.now, today(&st));
    put(&mut st, &or, me, PlaceId(81));
    st.sites
        .get_mut(site_a())
        .expect("site")
        .hazards
        .damage
        .insert(
            h,
            hz::PlaceDamage {
                level: 4,
                cause: hz::HazardCause::Quake,
                day: day.0,
            },
        );
    assert_eq!(
        flee_target(&st, &or, me, now),
        Some(STREET),
        "the home is in ruins"
    );
    st.people.get_mut(me).expect("me").ext.home = None;
    assert_eq!(flee_target(&st, &or, me, now), None);
}

/// Review pass 1: what is done at home brings a person home from wherever he stands, and the road is
/// paid; not into a burning home, and no other verb moves it.
#[test]
fn household_verbs_lead_home_from_the_street() {
    use we_mind::agency::schedule::Role;
    let or = street_oracles();
    let (mut st, ids) = on_the_street(29, &or);
    // the head lives alone at its address
    let me = ids[0];
    let (h, now, day) = (home(&st, me), st.now, today(&st));
    let road = |st: &WorldState, role: Role, at: Instant| {
        crate::agents::role_road_minutes(st, &or, me, role, at)
    };
    for verb in ["sleep", "eat", "cook", "buy", "wash", "rest", "pay_rent"] {
        assert_eq!(commute_target(&st, me, verb, now), Some(h), "{verb}");
    }
    for verb in ["drink", "talk", FLEE, "give", "wait", "check"] {
        assert_eq!(commute_target(&st, me, verb, now), None, "{verb}");
    }
    assert_eq!(
        (road(&st, Role::Sleep, now), road(&st, Role::Drink, now)),
        (WALK, 0)
    );
    // custody lets a person sleep (a restoring verb), but where it is held; once released it goes home
    let held = crate::law::law_custody(me, now);
    let released = crate::law::release(held.clone(), "law", now).expect("released");
    for (rec, to, minutes, place) in [(held, None, 0, STREET), (released, Some(h), WALK, h)] {
        let mut st = st.clone();
        let state = rec.state;
        st.society.captives.insert(me, rec);
        assert_eq!(
            (
                commute_target(&st, me, "sleep", now),
                road(&st, Role::Sleep, now)
            ),
            (to, minutes),
            "{state:?}"
        );
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), Some(now));
        assert!(out.done, "{state:?}: {:?}", out.verdict);
        assert_eq!(here(&st, me), Some(place), "{state:?}");
    }
    // the home burns for ten more minutes
    let site = st.sites.get(site_a()).expect("site");
    let until = site.ledger_minute(st.epoch, now) + 10;
    st.sites
        .get_mut(site_a())
        .expect("site")
        .hazards
        .burning
        .insert(
            h,
            hz::BurningPlace {
                fuel: we_hazards::physics::sky::Fuel::Timber,
                moisture_pct: 10.0,
                day: day.0,
                until,
            },
        );
    let out = now.saturating_add(Span::minutes(11));
    assert_eq!(
        (
            commute_target(&st, me, "sleep", now),
            road(&st, Role::Sleep, now)
        ),
        (None, 0),
        "burning"
    );
    assert_eq!(
        (
            commute_target(&st, me, "sleep", out),
            road(&st, Role::Sleep, out)
        ),
        (Some(h), WALK),
        "the fire is out"
    );
    let work = PlaceId(70);
    st.people
        .get_mut(me)
        .and_then(|p| p.econ.job.as_mut())
        .expect("a cook has a job")
        .place = Some(work);
    put(&mut st, &or, me, work);
    assert_eq!(
        (
            commute_target(&st, me, "sleep", now),
            commute_target(&st, me, "sleep", out)
        ),
        (None, Some(h)),
        "nor from work into the fire"
    );
    put(&mut st, &or, me, h);
    assert_eq!(
        (
            commute_target(&st, me, "sleep", out),
            road(&st, Role::Sleep, out)
        ),
        (None, 0),
        "at home"
    );
    put(&mut st, &or, me, STREET);
    st.people.get_mut(me).expect("me").control =
        ControlKind::External(we_contracts::keys::ControllerId(1));
    assert_eq!(
        (
            commute_target(&st, me, "sleep", out),
            road(&st, Role::Sleep, out)
        ),
        (Some(h), WALK),
        "who chose to sleep goes home to it, whoever drives him"
    );
}

/// Review pass 1: after the shift nobody walks from work into a home that is in ruins.
#[test]
fn a_worker_is_not_moved_into_a_ruined_home() {
    let or = street_oracles();
    let (base, ids) = on_the_street(29, &or);
    // the head lives alone at its address
    let (me, work) = (ids[0], PlaceId(70));
    let (h, now, day) = (home(&base, me), base.now, today(&base));
    for (level, place) in [(hz::DISPLACE_LEVEL - 1, h), (4, work)] {
        let mut st = base.clone();
        st.people
            .get_mut(me)
            .and_then(|p| p.econ.job.as_mut())
            .expect("a cook has a job")
            .place = Some(work);
        put(&mut st, &or, me, work);
        st.sites
            .get_mut(site_a())
            .expect("site")
            .hazards
            .damage
            .insert(
                h,
                hz::PlaceDamage {
                    level,
                    cause: hz::HazardCause::Quake,
                    day: day.0,
                },
            );
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), Some(now));
        assert!(out.done, "{:?}", out.verdict);
        assert_eq!(here(&st, me), Some(place), "damage level {level}");
    }
}

/// Review pass 1: who ran out of a lost home lives on the street only until the place graph names
/// the new dwelling. Without a job nothing else moves the person: the next night's sleep does.
#[test]
fn who_fled_a_lost_home_sleeps_in_the_new_one() {
    let or = street_oracles();
    let (mut st, ids) = on_the_street(43, &or);
    let (now, day) = (st.now, today(&st));
    crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(day.0 - 1), now, 1.0);
    let me = ids
        .into_iter()
        .find(|p| st.people.get(*p).is_some_and(|p| p.core.alive))
        .expect("a survivor");
    st.people.get_mut(me).expect("me").econ.job = None;
    let old = home(&st, me);
    put(&mut st, &or, me, old);
    let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, FLEE), Some(now));
    assert!(out.done, "{:?}", out.verdict);
    assert_eq!(here(&st, me), Some(STREET));
    // ten hours: the fear is gone, every house of the site is burnt and the graph is the old one
    crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
    assert!(
        st.people
            .get(me)
            .expect("me")
            .mind
            .fear
            .at(st.now.minute().0, &or.mind.morale)
            < 1.0
    );
    assert_eq!(here(&st, me), Some(STREET), "no roof yet");
    // the rebuilt graph names the place of the new address
    let new = PlaceId(950);
    st.people.get_mut(me).expect("me").ext.home = Some(new);
    let ev = crate::daily::advance_minutes(
        &mut st,
        &or,
        &mut NoExecutor,
        2 * we_core::time::STD_DAY_MINUTES,
    )
    .expect("advance");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(me) && verb.as_str() == "sleep")), "never slept");
    assert_eq!(here(&st, me), Some(new));
}

/// Review fix (spec-mind-perc:F4): the survivors of a household fire are frightened after they got
/// their new addresses, so who panics breaks off its action at once when the hosts' house stands. The loss is given with
/// a strong threat: an ordinary home fire, which kills one in 230, frightens too little for a panic (fire-buildings-10).
#[test]
fn a_panic_after_a_household_fire_breaks_off_for_the_hosts() {
    use we_hazards::local::{Displaced, HazardCause, WorldEffect};
    let or = oracles(false);
    let (mut base, ids) = on_the_street(31, &or);
    // Everybody has been at home since days before.
    let since = base.now.saturating_add(Span::std_days(-3));
    for pid in &ids {
        let inside = home(&base, *pid);
        base.whereabouts
            .relocate(ActorId::Person(*pid), inside, None, since);
    }
    let day = today(&base);
    let mut to_hosts = 0;
    for k in 0..200 {
        let mut st = base.clone();
        // the dice of the panic are keyed by the minute
        let at = st.now.saturating_add(Span::minutes(k));
        let late = at.minute().0 + 600;
        for pid in &ids {
            st.people.get_mut(*pid).expect("p").plan.busy_until = late;
        }
        let burnt = home(&base, ids[k as usize % ids.len()]);
        let event = format!("house_fire.test.{k}");
        let mut fx = Vec::new();
        for who in ids.iter().copied().filter(|p| home(&base, *p) == burnt) {
            fx.push(WorldEffect::Threat {
                event: event.clone(),
                person: who,
                lethality: 0.5,
            });
            fx.push(WorldEffect::Displaced {
                event: event.clone(),
                person: who,
                displaced: Displaced {
                    day: day.0,
                    cause: HazardCause::HouseFire,
                    home: Some(burnt),
                },
                inside: true,
            });
        }
        crate::hazards::apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
        let acting = crate::agents::actors(&st, Some(site_a()));
        for me in ids.iter().filter(|p| acting.contains(p)) {
            let p = st.people.get(*me).expect("p");
            let runs = p.mind.fear.at(at.minute().0, &or.mind.morale)
                >= or.mind.morale.flee_threshold
                && flee_target(&st, &or, *me, at).is_some();
            assert_eq!(
                p.plan.busy_until,
                if runs { at.minute().0 } else { late },
                "{me:?} on try {k}"
            );
            to_hosts += usize::from(runs);
        }
    }
    assert!(to_hosts > 0, "nobody panicked whose hosts' house stands");
}

/// Review pass 1: a person whose home is lost flees to the household members that took it in,
/// unless their house is lost too.
#[test]
fn a_person_who_lost_its_home_flees_to_its_hosts() {
    let or = oracles(false);
    let (mut st, ids) = on_the_street(31, &or);
    let me = ids[0];
    let (now, day) = (st.now, today(&st));
    let from = st
        .people
        .get(me)
        .and_then(|p| p.ext.address)
        .expect("address");
    let lost = Some(home(&st, me));
    // Lost before today.
    let at = st.clock_of(me).day_start(LocalDay(day.0 - 1));
    st.people.get_mut(me).expect("me").ext.displaced = Some(crate::wide::Displaced {
        day: LocalDay(day.0 - 1),
        cause: "house_fire".to_string(),
        from,
        home: lost,
        at,
    });
    crate::homes::assign(&mut st);
    let address = |p: PersonId| st.people.get(p).and_then(|p| p.ext.address);
    let host = ids
        .iter()
        .copied()
        .find(|p| *p != me && address(*p) == address(me))
        .expect("moved in with its household");
    let roof = home(&st, host);
    assert_ne!(roof, home(&st, me));
    assert_eq!(
        commute_target(&st, me, "sleep", now),
        Some(roof),
        "the night is spent there too"
    );
    let mut lost_too = st.clone();
    let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, FLEE), Some(now));
    assert!(out.done, "{:?}", out.verdict);
    assert_eq!(here(&st, me), Some(roof));
    lost_too
        .sites
        .get_mut(site_a())
        .expect("site")
        .hazards
        .damage
        .insert(
            roof,
            hz::PlaceDamage {
                level: 4,
                cause: hz::HazardCause::Quake,
                day: day.0,
            },
        );
    assert_eq!(flee_target(&lost_too, &or, me, now), None);
}

/// An unconscious man can only lie there: every act of his is refused by the law of the body, and nothing is
/// logged of it.
#[test]
fn the_unconscious_do_nothing_but_wait() {
    let or = oracles(false);
    let (mut st, ids) = world(29, &or);
    let me = ids[0];
    let now = st.now;
    st.people
        .get_mut(me)
        .and_then(|p| p.body.as_mut())
        .expect("body")
        .vit
        .loc_cause = Some(we_body::types::LocCause::Shock);
    for verb in ["work", "rest", "eat"] {
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, verb), Some(now));
        assert!(!out.done && out.n == 0, "{verb}: {out:?}");
        assert_eq!(
            out.verdict.code.as_ref().map(|c| c.as_str()),
            Some("body.senseless"),
            "{verb}"
        );
        assert_eq!(
            out.verdict.law.as_ref().map(|c| c.as_str()),
            Some("body"),
            "{verb}"
        );
    }
    assert!(judge(&st, &or, &req(me, "wait")).ok);
}

/// Who sleeps does nothing of the catalogue but sleep on, wait and get up, and who gets up is awake and free from then on.
#[test]
fn a_sleeper_can_only_sleep_on_or_get_up() {
    let or = oracles(false);
    let (mut st, ids) = world(29, &or);
    let me = ids[0];
    let now = st.now;
    let sleep = crate::tests::with_args(req(me, "sleep"), serde_json::json!({ "minutes": 300 }));
    let (out, _) = run(&mut st, &or, &mut NoExecutor, &sleep, Some(now));
    assert!(out.done, "{out:?}");
    st.now = now.saturating_add(Span::minutes(60));
    let then = st.now;
    let mut free = Vec::new();
    for row in CATALOG {
        let (out, _) = run(
            &mut st.clone(),
            &or,
            &mut NoExecutor,
            &req(me, row.verb),
            Some(then),
        );
        let code = out.verdict.code.as_ref().map(|c| c.as_str());
        let waits = matches!(row.handler, Handler::None | Handler::Wait);
        // What the request lacks is told first.
        if code == Some("body.asleep") || waits || code.is_some_and(|c| !c.starts_with("handler."))
        {
            continue;
        }
        free.push(row.verb);
    }
    assert_eq!(free, ["sleep", "stand"]);
    let up = &mut crate::ports::LocalExecutor;
    let (out, _) = run(&mut st, &or, up, &req(me, "stand"), Some(then));
    assert!(out.done, "{out:?}");
    assert!(crate::contacts::awake_at(&st, me, then));
    let p = st.people.get(me).expect("me");
    assert!(p.ext.woke <= then.minute().0 && p.plan.busy_until <= then.minute().0 + 1);
    assert!(judge(&st, &or, &req(me, "rest")).ok);
}

/// A wound wakes who sleeps, and he is free to see to it; the unconscious lies on.
#[test]
fn a_wound_wakes_a_sleeper_but_not_the_unconscious() {
    use we_contracts::scales::WoundKind;
    let or = oracles(false);
    for senseless in [false, true] {
        let (mut st, ids) = world(29, &or);
        let (me, now) = (ids[0], st.now);
        let ctx = st.step_ctx(me, now);
        let p = st.people.get_mut(me).expect("me");
        let until = now.minute().0 + 600;
        (p.plan.busy_until, p.ext.woke) = (until, until);
        let b = p.body.as_mut().expect("body");
        b.fall_asleep(Some(600.0), None, &ctx, &mut Vec::new());
        b.vit.loc_cause = senseless.then_some(we_body::types::LocCause::Alcohol);
        let cut = we_contracts::effect::WoundSpec {
            id: None,
            part: Some(we_contracts::scales::BodyPart::LeftArm),
            kind: WoundKind::Cut,
            severity: 2,
            bleed_ml_min: 20.0,
            dirty_water: false,
        };
        let who = ActorId::Person(me);
        let fx = [Effect::Wound { who, wound: cut }];
        crate::effects::apply_effects(&mut st, &or, &fx, None, now).expect("a wound");
        assert_eq!(crate::contacts::awake_at(&st, me, now), !senseless);
        let busy = st.people.get(me).expect("me").plan.busy_until;
        assert_eq!(busy, if senseless { until } else { now.minute().0 });
    }
}

/// The guard does not let a prisoner walk off, and a soldier does not leave for another town.
#[test]
fn service_keeps_a_soldier_from_a_journey() {
    let or = oracles(false);
    let (mut st, ids) = world(29, &or);
    let me = ids[2];
    let trip = travel_request(me, crate::tests::site_b());
    let code = |st: &WorldState| judge(st, &or, &trip).code.map(|c| c.as_str().to_string());
    assert!(judge(&st, &or, &trip).ok);
    let way = journeys(&st, &or, me);
    assert!(
        matches!(way[..], [(to, minutes)] if to == crate::tests::site_b() && minutes > 0),
        "{way:?}"
    );
    assert_eq!(
        judge(&st, &or, &travel_request(me, site_a()))
            .code
            .map(|c| c.as_str().to_string())
            .as_deref(),
        Some("already_here")
    );
    let now = st.now;
    st.society
        .captives
        .insert(me, crate::law::law_custody(me, now));
    assert_eq!(code(&st).as_deref(), Some("law.custody"));
    assert!(journeys(&st, &or, me).is_empty());
    st.society.captives.remove(&me);
    let squad = crate::polity::SquadMembership {
        unit: "ten".to_string(),
        rank: crate::polity::Rank::Private,
        leader: ids[0],
        enemy: we_core::id::PolityId(1),
        kit: false,
    };
    st.people.get_mut(me).expect("me").ext.squad = Some(squad);
    assert_eq!(code(&st).as_deref(), Some("law.service"));
    assert_eq!(st.people.get(me).expect("me").core.site, site_a());
}
