//! Tests of journeys between settlements: where a traveller is, what the road costs him, and what waits at home.

use super::*;
use crate::action::{self, NoExecutor};
use crate::state::Journey;
use crate::tests::{oracles, req, site_a, site_b, with_args, world};
use std::sync::Arc;
use we_contracts::keys::PolityId;
use we_contracts::scales::TravelMode;
use we_core::units::Money;
use we_mind::person::money::{Home, Housing};

/// Minutes of 78.626 km at 1.25 m/s for a third of the day: 78626 / (1.25 * 60 / 3) = 3145.05.
const WAY_MIN: i64 = 3146;
const KM: f64 = 78.62618767687454;

/// The test world with site b beside site a, on the same latitude a degree further east. Everybody can pay his food,
/// and nobody dies of age or falls ill.
fn near(or: &mut WorldOracles) -> (WorldState, Vec<PersonId>) {
    or.body
        .illnesses
        .values_mut()
        .for_each(|s| (s.contagion, s.herd_leap, s.wild_leap) = (0.0, 0.0, 0.0));
    let (mut st, ids) = world(44, or);
    let b = st.sites.get_mut(site_b()).expect("b");
    (b.lat, b.lon, b.local_day) = (45.0, 11.0, crate::time::SiteDay::unit(1440, 11.0));
    for (_, p) in st.people.iter_mut() {
        p.econ.wallet.cash = Money(1_000_000);
        p.core.dies = Instant::MAX;
    }
    (st, ids)
}

/// He sets out now from site a to site b.
fn leave(st: &mut WorldState, pid: PersonId, minutes: i64, walk_ms: Option<f64>) -> Instant {
    let depart = st.now;
    let arrive = depart.saturating_add(Span::minutes(minutes));
    let mode = if walk_ms.is_some() {
        TravelMode::Foot
    } else {
        TravelMode::Rail
    };
    road::set_out(
        st,
        pid,
        Journey {
            from: site_a(),
            to: site_b(),
            depart,
            arrive,
            km: KM,
            mode,
            walk_ms,
            lived: depart,
        },
    );
    arrive
}

fn to(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<(Instant, SimEvent)> {
    advance_timed(st, or, &mut NoExecutor, until).expect("advance")
}

#[test]
fn he_is_nowhere_until_he_arrives() {
    let mut or = oracles(true);
    let (mut st, ids) = near(&mut or);
    let me = ids[2];
    let arrive = leave(&mut st, me, WAY_MIN, Some(1.25));
    let nowhere = |st: &WorldState| {
        assert!(st.people.get(me).expect("me").on_road());
        assert!(!st.residents(site_a()).contains(&me) && !st.residents(site_b()).contains(&me));
        assert!(st.whereabouts.bound_for(ActorId::Person(me)).is_none());
    };
    nowhere(&st);
    let ev = to(&mut st, &or, arrive.saturating_add(Span::minutes(-1)));
    nowhere(&st);
    assert!(!ev
        .iter()
        .any(|(_, e)| matches!(e, SimEvent::JourneyEnded { .. })));
    let ev = to(&mut st, &or, arrive);
    let ended: Vec<&(Instant, SimEvent)> = ev
        .iter()
        .filter(|(_, e)| matches!(e, SimEvent::JourneyEnded { .. }))
        .collect();
    assert_eq!(
        ended,
        [&(
            arrive,
            SimEvent::JourneyEnded {
                who: me,
                site: site_b(),
                at: arrive
            }
        )]
    );
    let p = st.people.get(me).expect("me");
    assert!(p.is_at(site_b()) && p.home_site() == site_a() && st.residents(site_b()).contains(&me));
    assert_eq!(p.ext.trail.last(), Some(&(site_b(), arrive)));
}

/// The road costs the food a man buys on it, and walking costs more of him than riding.
#[test]
fn the_road_costs_food_money_and_effort() {
    // 3 + 0.5 * (1.25 - 1.1176) / 0.22352 = 3.296 MET for a third of the day, 1 for the rest.
    let met = we_acts::walk_met(1.25).expect("a pace");
    assert!(
        (met - 3.296).abs() < 1e-3 && ((met * 480.0 + 960.0) / 1440.0 - 1.765).abs() < 1e-3,
        "{met}"
    );
    let run = |walk_ms: Option<f64>| {
        let mut or = oracles(true);
        let (mut st, ids) = near(&mut or);
        let me = ids[2];
        let p = st.people.get_mut(me).expect("me");
        (p.econ.stock, p.econ.larder) = Default::default();
        p.econ.dues = Vec::new();
        for site in [site_a(), site_b()] {
            let stall = we_contracts::effect::FoodAt::Market(site);
            crate::larder::stock(&mut st, stall, &[("groceries", 30.0)]);
        }
        let arrive = leave(&mut st, me, WAY_MIN, walk_ms);
        // The journey alone, so that the books show nobody else.
        let tills = |st: &WorldState| -> i64 {
            let of = |s| st.accounts.balance(crate::prices::till(st, s)).0;
            [site_a(), site_b()].map(of).iter().sum()
        };
        let before = tills(&st);
        road::settle(&mut st, &or, arrive);
        let p = st.people.get(me).expect("me");
        assert!(p.core.alive && !p.on_road());
        let spent = 1_000_000 - p.econ.wallet.cash.0;
        assert_eq!(tills(&st) - before, spent, "the money went to the shops");
        let r = &p.body.as_ref().expect("body").needs.reserves;
        (spent, r.store_kcal + 7700.0 * r.kg)
    };
    let (walked, ridden) = (run(Some(1.25)), run(None));
    // Meals follow what a body has spent: who walks has to buy more, and it does not make up for all of the road.
    assert!(ridden.0 > 0 && walked.0 > ridden.0, "{walked:?} {ridden:?}");
    assert!(
        walked.1 < ridden.1,
        "who rides comes with more left: {walked:?} {ridden:?}"
    );
}

/// Who has nothing goes hungry on the road, and on a road long enough he dies on it.
#[test]
fn a_penniless_traveller_starves() {
    let run = |days: i64, cash: i64| {
        let mut or = oracles(true);
        let (mut st, ids) = near(&mut or);
        let me = ids[2];
        let p = st.people.get_mut(me).expect("me");
        (p.econ.stock, p.econ.larder) = Default::default();
        (p.econ.wallet.cash, p.econ.dues) = (Money(cash), Vec::new());
        for site in [site_a(), site_b()] {
            let stall = we_contracts::effect::FoodAt::Market(site);
            crate::larder::stock(&mut st, stall, &[("groceries", 300.0)]);
        }
        let arrive = leave(&mut st, me, days * 1440, Some(1.25));
        let ev = road::settle(&mut st, &or, arrive);
        let p = st.people.get(me).expect("me");
        let died = ev.iter().find_map(|(t, e)| match e {
            SimEvent::PersonDied { who, .. } if *who == me => Some(*t),
            _ => None,
        });
        (
            p.core.alive,
            p.is_at(site_b()),
            // The body of the dead is matter that lies by the road.
            p.body.as_ref().map(|b| b.needs.reserves.kg),
            died.map(|t| t < arrive),
        )
    };
    let (poor, fed) = (run(20, 0), run(20, 1_000_000));
    assert!(
        poor.0 && fed.0 && poor.2.is_some() && poor.2 < fed.2,
        "{poor:?} {fed:?}"
    );
    let (alive, there, _, before) = run(400, 0);
    assert!(
        !alive && !there && before == Some(true),
        "he dies on the road and never arrives"
    );
}

/// The road is the same in one advance, in slices and through a fold.
#[test]
fn one_road_on_every_path() {
    for lod in [Lod::Background, Lod::Statistical] {
        let run = |max_catchup_days: u32, step: i64| {
            let mut or = oracles(true);
            or.cfg.max_catchup_days = max_catchup_days;
            let (mut st, ids) = near(&mut or);
            let me = ids[2];
            for site in [site_a(), site_b()] {
                st.set_site_lod(site, lod).expect("lod");
            }
            let arrive = leave(&mut st, me, WAY_MIN, Some(1.25));
            let until = st.now.saturating_add(Span::minutes(WAY_MIN + 30 * 1440));
            let mut ev = Vec::new();
            while st.now < until {
                let next = st.now.saturating_add(Span::minutes(step)).min(until);
                ev.extend(to(&mut st, &or, next));
            }
            let mine: Vec<(Instant, SimEvent)> = ev
                .into_iter()
                .filter(|(t, e)| {
                    *t <= arrive
                        && matches!(
                            e,
                            SimEvent::JourneyEnded { .. }
                                | SimEvent::Birthday { .. }
                                | SimEvent::Body { .. }
                        )
                })
                .collect();
            let p = st.people.get(me).expect("me");
            assert!(p.is_at(site_b()));
            (mine, p.ext.trail.clone(), st.fingerprint().expect("fp"))
        };
        let one = run(400, 40 * 1440);
        assert_eq!(one, run(400, 7 * 60), "{lod:?}: in slices of seven hours");
        let folded = run(5, 40 * 1440);
        assert_eq!(
            (one.0, one.1),
            (folded.0, folded.1),
            "{lod:?}: through a fold"
        );
    }
}

/// He comes to a settlement whose days since the last step were lived by others: a hazard of them does not hurt him.
#[test]
fn he_does_not_live_the_days_a_settlement_missed() {
    use we_hazards::local as hz;
    let (_, mut or) = crate::tests::stormy_world(44);
    let (mut st, ids) = near(&mut or);
    let me = ids[2];
    st.set_site_lod(site_b(), Lod::Statistical).expect("lod");
    let arrive = leave(&mut st, me, WAY_MIN, Some(1.25));
    // A storm at site b on the day before he comes, drawn already.
    let epoch = st.epoch;
    let s = st.sites.get_mut(site_b()).expect("b");
    s.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
    let day = s.clock(epoch).local(arrive).day.0 - 1;
    s.hazards.state.day = Some(day);
    let data = hz::HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    s.hazards.events.push(hz::HazardEvent {
        id: "only.x".into(),
        day,
        minute: 600,
        dur_min: 60,
        near: true,
        start: day * 1440 + 600,
        data,
    });
    to(&mut st, &or, arrive);
    st.set_site_lod(site_b(), Lod::Active).expect("lod");
    settle_missed(&mut st, &or);
    let met = st
        .sites
        .get(site_b())
        .expect("b")
        .hazards
        .applied
        .get("only.x")
        .cloned()
        .unwrap_or_default();
    assert!(!met.contains(&me), "he was not there: {met:?}");
    assert!(st
        .people
        .get(me)
        .expect("me")
        .body
        .as_ref()
        .expect("body")
        .wounds
        .is_empty());
}

/// No wage for the days away, and the rent of them is owed.
#[test]
fn no_wage_for_the_days_away() {
    let mut or = oracles(true);
    let (mut st, ids) = near(&mut or);
    let me = ids[2];
    let clock = st.sites.get(site_a()).expect("a").clock(st.epoch);
    let start = clock
        .day_start(LocalDay(clock.local(st.now).day.0 + 1))
        .saturating_add(Span::minutes(60));
    st.set_site_lod(site_a(), Lod::Background).expect("lod");
    to(&mut st, &or, start);
    let day = clock.local(st.now).day.0;
    {
        let e = &mut st.people.get_mut(me).expect("me").econ;
        let job = e.job.as_mut().expect("job");
        job.owed_s = 7.0;
        e.home = Some(Home {
            place: None,
            housing: Housing::Rented,
            rent: Money(300),
            paid_to: LocalDay(day + 2),
            landlord: Party::World,
        });
    }
    let arrive = leave(&mut st, me, WAY_MIN, Some(1.25));
    to(&mut st, &or, arrive);
    let p = st.people.get(me).expect("me");
    assert!(
        p.econ.job.is_none() && p.econ.home.is_none(),
        "both wait at home"
    );
    // Twelve days after he left he is back.
    let back = start.saturating_add(Span::minutes(12 * 1440));
    let depart = back.saturating_add(Span::minutes(-WAY_MIN));
    to(&mut st, &or, depart);
    road::set_out(
        &mut st,
        me,
        Journey {
            from: site_b(),
            to: site_a(),
            depart,
            arrive: back,
            km: KM,
            mode: TravelMode::Foot,
            walk_ms: Some(1.25),
            lived: depart,
        },
    );
    to(&mut st, &or, back);
    let p = st.people.get(me).expect("me");
    assert!(p.is_at(site_a()) && p.ext.left.is_none());
    // Nobody worked and nobody paid meanwhile.
    assert_eq!(p.econ.job.as_ref().expect("job").owed_s, 7.0);
    let home = p.econ.home.as_ref().expect("home");
    assert_eq!(home.paid_to, LocalDay(day + 2));
    assert!(
        we_mind::person::money::rent_owed(home, LocalDay(day + 12)).0 > 0,
        "the rent is owed"
    );
}

fn travel(me: PersonId, cell: u64) -> we_contracts::actions::ActionRequest {
    with_args(
        req(me, "travel"),
        serde_json::json!({"cell": cell, "nth": 0}),
    )
}

struct NoRoute;
impl crate::oracles::TripOracle for NoRoute {
    fn trip(
        &self,
        _from: SiteId,
        _to: SiteId,
        _year: i64,
    ) -> Result<we_contracts::world::Trip, crate::oracles::TripUnavailable> {
        Err(crate::oracles::TripUnavailable::NoRoute)
    }
}

/// The judge and the handler refuse the same journeys with the same words.
#[test]
fn refusals() {
    let mut or = oracles(true);
    let (mut st, ids) = near(&mut or);
    let me = ids[2];
    let refused = |st: &WorldState, or: &WorldOracles, cell: u64| {
        let r = travel(me, cell);
        let judged = action::judge(st, or, &r)
            .code
            .map(|c| c.as_str().to_string());
        let (out, _) = action::run(&mut st.clone(), or, &mut NoExecutor, &r, None);
        assert_eq!(out.code().map(|c| c.as_str().to_string()), judged);
        judged
    };
    assert_eq!(refused(&st, &or, 1).as_deref(), Some("already_here"));
    assert_eq!(refused(&st, &or, 99).as_deref(), Some("place.unknown"));
    let mut closed = oracles(true);
    closed.trips = Some(Arc::new(NoRoute));
    assert_eq!(refused(&st, &closed, 2).as_deref(), Some("place.no_road"));
    st.people.get_mut(me).expect("me").ext.squad = Some(crate::polity::SquadMembership {
        unit: "u1".to_string(),
        rank: crate::polity::Rank::Private,
        leader: ids[0],
        enemy: PolityId(2),
        kit: false,
    });
    assert_eq!(
        refused(&st, &or, 2).as_deref(),
        Some("law.service"),
        "a soldier does not travel"
    );
    st.people.get_mut(me).expect("me").ext.squad = None;
    leave(&mut st, me, WAY_MIN, Some(1.25));
    assert_eq!(refused(&st, &or, 2).as_deref(), Some("travelling"));
}

struct Railway;
impl crate::oracles::TripOracle for Railway {
    fn trip(
        &self,
        _from: SiteId,
        _to: SiteId,
        _year: i64,
    ) -> Result<we_contracts::world::Trip, crate::oracles::TripUnavailable> {
        Ok(we_contracts::world::Trip {
            km: 120.0,
            minutes: 60,
            mode: TravelMode::Rail,
        })
    }
}

/// A railway carries whom his legs do not.
#[test]
fn rails_carry_the_lame() {
    let mut or = oracles(true);
    or.trips = Some(Arc::new(Railway));
    let (mut st, ids) = near(&mut or);
    let me = ids[2];
    let b = st
        .people
        .get_mut(me)
        .and_then(|p| p.body.as_mut())
        .expect("body");
    for part in [
        we_core::scale::BodyPart::LeftLeg,
        we_core::scale::BodyPart::RightLeg,
    ] {
        assert!(wound_body(
            b,
            &WoundSpec {
                id: None,
                part: Some(part),
                kind: WoundKind::Blunt,
                severity: 5,
                bleed_ml_min: 0.0,
                dirty_water: false
            }
        ));
    }
    let start = st.now;
    let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &travel(me, 2), None);
    assert!(out.done, "{:?}", out.verdict);
    let j = st
        .people
        .get(me)
        .and_then(|p| p.ext.journey.clone())
        .expect("on the way");
    assert_eq!(
        (j.arrive, j.walk_ms),
        (start.saturating_add(Span::minutes(60)), None)
    );
    to(&mut st, &or, j.arrive);
    assert!(st.people.get(me).expect("me").is_at(site_b()));
}

/// His home waits for him: nobody else gets it meanwhile, and a burnt one is not given back.
#[test]
fn his_home_waits_for_him() {
    for burnt in [false, true] {
        let mut or = oracles(true);
        let (mut st, ids) = near(&mut or);
        let me = ids[2];
        let address = st
            .people
            .get(me)
            .expect("me")
            .ext
            .address
            .expect("an address");
        let arrive = leave(&mut st, me, WAY_MIN, Some(1.25));
        let mut new = std::collections::BTreeSet::new();
        for i in 0..5 {
            let mut init = crate::state::PersonInit::new(format!("new{i}"), site_a());
            init.age = Some(30.0);
            new.insert(st.add_person(&or, init).expect("person").0);
        }
        crate::homes::assign_new(&mut st, &new);
        assert!(
            new.iter()
                .all(|p| st.people.get(*p).expect("p").ext.address != Some(address)),
            "his home is not given away"
        );
        to(&mut st, &or, arrive);
        if burnt {
            let at = st.now;
            let day = st
                .sites
                .get(site_a())
                .expect("a")
                .clock(st.epoch)
                .local(at)
                .day;
            let damage = crate::wide::Damage {
                level: 4,
                cause: "fire".to_string(),
                day,
                at,
            };
            st.sites
                .get_mut(site_a())
                .expect("a")
                .wide
                .damage
                .insert(address.to_string(), damage);
        }
        let depart = st.now;
        let back = depart.saturating_add(Span::minutes(60));
        road::set_out(
            &mut st,
            me,
            Journey {
                from: site_b(),
                to: site_a(),
                depart,
                arrive: back,
                km: 120.0,
                mode: TravelMode::Rail,
                walk_ms: None,
                lived: depart,
            },
        );
        road::settle(&mut st, &or, back);
        let now = st.people.get(me).expect("me").ext.address;
        assert_eq!(now == Some(address), !burnt, "burnt {burnt}: {now:?}");
        assert!(now.is_some(), "he has a roof");
    }
}

/// The larder of a traveller goes with him.
#[test]
fn he_eats_his_own_bread_first() {
    let mut or = oracles(true);
    let (mut st, ids) = near(&mut or);
    let me = ids[2];
    let p = st.people.get_mut(me).expect("me");
    p.econ.stock = Default::default();
    p.econ.dues = Vec::new();
    let larder = we_contracts::effect::FoodAt::Of(Party::Person(me));
    crate::larder::stock(&mut st, larder, &[("portion", 20.0)]);
    let before = crate::larder::kcal_in(&st, me);
    let arrive = leave(&mut st, me, WAY_MIN, Some(1.25));
    road::settle(&mut st, &or, arrive);
    let p = st.people.get(me).expect("me");
    assert_eq!(p.econ.wallet.cash, Money(1_000_000));
    assert!(crate::larder::kcal_in(&st, me) < before);
}
