//! Who falls ill in a settlement \[NEW\]: the contacts of the day, the first cases that come without one, and the foul
//! water of its wells and streams. The course of an illness is the body's (`we_body::illness`); this module says who
//! gets one, once a day and site, with dice keyed by the person and the local day.
use crate::det::{stream, D_ILL};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_body::illness::{IllnessSeason, FOOD_POISONING};
use we_body::params::BodyParams;
use we_body::types::IllnessId;
use we_contracts::genesis::TechTier;
use we_core::id::{PersonId, SiteId};
use we_core::time::{Instant, LocalDay, Span, STD_YEAR_MIN};

/// People close together give each other more: (people / 1000)^(1/4), 0.25..=2. \[unverified\]
pub fn crowding(people: u64) -> f64 {
    we_core::math::powf(people as f64 / 1000.0, 0.25).clamp(0.25, 2.0)
}

/// Chance of at least one case on a local day at `per_year` cases a standard year.
fn chance(per_year: f64, day_min: u32) -> f64 {
    1.0 - we_core::math::exp(-per_year * f64::from(day_min) / STD_YEAR_MIN as f64)
}

/// What the dice of one local day of a site need.
struct SiteDayFacts {
    lat: f64,
    lon: f64,
    day_min: u32,
    start: Instant,
    crowd: f64,
}

impl SiteDayFacts {
    /// Mean outside air of the day before, which is known at every hour of the day.
    fn air(&self, or: &WorldOracles) -> Option<f64> {
        crate::sky::day_air(or, self.lat, self.lon, self.day_min, self.start)
    }
}

/// None: no such site, or nobody has counted its people at that day.
fn day_of(st: &WorldState, or: &WorldOracles, site: SiteId, day: LocalDay) -> Option<SiteDayFacts> {
    let s = st.sites.get(site)?;
    let start = s.clock(st.epoch).day_start(day);
    let crowd = crowding(crate::daily::people_at(st, or, site, start)?);
    Some(SiteDayFacts {
        lat: s.lat,
        lon: s.lon,
        day_min: s.day_min(),
        start,
        crowd,
    })
}

/// The local day index at `at` when the common water of the site is foul on that day. A pure function of the seed, the
/// site and the day: everybody who drinks there that day drinks the same water. A Modern settlement treats its water.
/// Without the weather no season is known, and the answer is None (`take_ill` tells the gap).
pub fn water_fouled(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<i64> {
    let s = st.sites.get(site)?;
    if s.tech >= TechTier::Modern || or.cfg.foul_days_per_year <= 0.0 {
        return None;
    }
    let day = s.clock(st.epoch).local(at).day;
    let f = day_of(st, or, site, day)?;
    let u = stream(st.seed, D_ILL).sub("water").sub(site).unit(day.0);
    let peak = or.cfg.foul_days_per_year * f.crowd;
    // First against the peak of the season: the weather is not read on most days.
    if u >= chance(peak, f.day_min) {
        return None;
    }
    let air = f.air(or)?;
    (u < chance(peak * IllnessSeason::Warm.factor(air), f.day_min)).then_some(day.0)
}

/// The name of an illness: the one its events carry.
pub fn name_of(id: IllnessId, p: &BodyParams) -> String {
    match p.illnesses.get(&id) {
        Some(s) => s.name.clone(),
        None if id == IllnessId::named(FOOD_POISONING) => FOOD_POISONING.to_string(),
        None => format!("{id:?}"),
    }
}

/// The illnesses a site's residents catch over the local day that ends at `at`: from the ill at their place, as first
/// cases of the season, and, on a folded day nobody lives in his body, from the water of the site. It runs before the
/// bodies live the day, so a course starts with the day.
pub(crate) fn take_ill(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    folded: bool,
    out: &mut Vec<SimEvent>,
) {
    let Some(s) = st.sites.get(site) else { return };
    let within = at.saturating_add(Span::ms(-1));
    let (day, day_min) = (s.clock(st.epoch).local(within).day, f64::from(s.day_min()));
    let mut no_season = or.weather.is_none();
    let facts = if no_season {
        None
    } else {
        day_of(st, or, site, day)
    };
    let since = at.saturating_add(-s.local_day.len);
    let contacts = crate::daily::illness_contacts(st, site, since, at);
    let foul = if folded {
        water_fouled(st, or, site, within)
    } else {
        None
    };
    let first: Vec<(IllnessId, &str, f64, IllnessSeason)> = or
        .body
        .illnesses
        .iter()
        .filter(|(_, spec)| spec.cases_per_year > 0.0)
        .map(|(id, spec)| (*id, spec.name.as_str(), spec.cases_per_year, spec.season))
        .collect();
    // The air is read once, for the first case that lies under the peak.
    let mut air: Option<Option<f64>> = None;
    let seed = st.seed;
    for pid in st.residents(site) {
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
        let held = p.scene_held.is_some();
        let Some(b) = p.body.as_mut().filter(|b| b.vit.alive) else {
            continue;
        };
        let mut caught: Vec<IllnessId> = Vec::new();
        for (ill, n) in contacts.get(&pid).into_iter().flatten() {
            // Whole carriers, and how much of each he had.
            let whole = n.ceil().max(1.0);
            if b.expose_on(*ill, whole as u32, n / whole, day.0, day_min, &or.body) {
                caught.push(*ill);
            }
        }
        if let Some(f) = &facts {
            for (id, name, cases, season) in &first {
                let u = stream(seed, D_ILL)
                    .sub("first")
                    .sub(pid)
                    .sub(*name)
                    .unit(day.0);
                let peak = cases * f.crowd;
                if u >= chance(peak, f.day_min) {
                    continue;
                }
                let Some(air_c) = *air.get_or_insert_with(|| f.air(or)) else {
                    no_season = true;
                    continue;
                };
                if u < chance(peak * season.factor(air_c), f.day_min)
                    && b.fall_ill(*id, None, day.0, day_min, &or.body)
                {
                    caught.push(*id);
                }
            }
        }
        // Who lives the day in his body drinks this water in his ration.
        if let Some(d) = foul.filter(|_| folded && !held && !b.course_open(&or.body)) {
            caught.extend(b.expose_water(d, day_min, &or.body));
        }
        out.extend(caught.into_iter().map(|id| SimEvent::FellIll {
            who: pid,
            illness: name_of(id, &or.body),
        }));
    }
    if no_season {
        out.extend(st.gap("sim.illness.no_weather", format!("{site:?}")));
    }
}

/// THE one call that gives a person an illness from outside the daily contacts (the pandemic of the cataclysms). His body
/// is brought to `at` first, so that the course starts there. No row when he is dead, has it, or is immune.
pub fn give(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    id: IllnessId,
    severe: Option<bool>,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(p) = st.people.get(pid).filter(|p| p.core.alive) else {
        return out;
    };
    let Some(b) = p.body.as_ref() else { return out };
    if p.cursor < at {
        if b.course_open(&or.body) {
            out.extend(crate::daily::catch_up_person(st, or, pid, at));
        } else {
            crate::daily::rest_person(st, pid, at);
        }
    }
    let lt = st.clock_of(pid).local(at);
    let Some(p) = st.people.get_mut(pid).filter(|p| p.core.alive) else {
        return out;
    };
    let Some(b) = p.body.as_mut().filter(|b| b.vit.alive) else {
        return out;
    };
    if b.fall_ill(id, severe, lt.day.0, f64::from(lt.day_minutes), &or.body) {
        out.push(SimEvent::FellIll {
            who: pid,
            illness: name_of(id, &or.body),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::daily::{advance_timed, fold_timed};
    use crate::state::PersonInit;
    use crate::tests::{oracles, site_a, site_b, world};
    use std::collections::BTreeSet;
    use we_core::id::{ActorId, PlaceId};
    use we_core::sched::Lod;

    const COLD: &str = "common_cold";
    const HOME: PlaceId = PlaceId(901);

    /// The world out of focus, nobody due to die, the first five people in one room.
    fn village(seed: u64, or: &WorldOracles) -> (WorldState, Vec<PersonId>) {
        let (mut st, ids) = world(seed, or);
        st.set_site_lod(site_a(), Lod::Background).expect("site a");
        for (_, p) in st.people.iter_mut() {
            p.core.dies = Instant::MAX;
        }
        for id in &ids[..5] {
            st.whereabouts
                .relocate(ActorId::Person(*id), HOME, None, st.now);
        }
        (st, ids)
    }

    fn only(or: &mut WorldOracles, name: &str, cases: f64, virulence: f64) {
        for (_, spec) in or.body.illnesses.iter_mut() {
            spec.cases_per_year = if spec.name == name { cases } else { 0.0 };
            spec.virulence = virulence;
        }
        or.cfg.foul_days_per_year = 0.0;
    }

    fn falls(rows: &[(Instant, SimEvent)], name: &str) -> BTreeSet<(PersonId, Instant)> {
        rows.iter()
            .filter_map(|(t, e)| match e {
                SimEvent::FellIll { who, illness } if illness == name => Some((*who, *t)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn numbers_of_the_season_and_the_crowd() {
        assert!((crowding(1000) - 1.0).abs() < 1e-12 && (crowding(16_000) - 2.0).abs() < 1e-12);
        assert!((crowding(62) - 0.499).abs() < 1e-3);
        assert_eq!((crowding(0), crowding(u64::MAX)), (0.25, 2.0));
        assert!((chance(1.2 * IllnessSeason::Cold.factor(0.0), 1440) - 0.003_282).abs() < 1e-6);
        assert!((chance(1.2 * IllnessSeason::Cold.factor(20.0), 1440) - 0.000_657).abs() < 1e-6);
        assert_eq!(chance(0.0, 1440), 0.0);
    }

    #[test]
    fn an_illness_has_a_name() {
        let or = oracles(false);
        assert_eq!(name_of(IllnessId::named(COLD), &or.body), COLD);
        assert_eq!(
            name_of(IllnessId::named(FOOD_POISONING), &or.body),
            FOOD_POISONING
        );
    }

    /// A first case comes on the day its own dice say, never at a rate of 0, and then spreads in the room.
    #[test]
    fn the_first_cold_comes_and_spreads() {
        let mut or = oracles(true);
        only(&mut or, COLD, 400.0, 0.0);
        let (start, ids) = village(41, &or);
        let site = start.site(site_a()).expect("site a").clone();
        let clock = site.clock(start.epoch);
        let mut st = start.clone();
        let until = start.now.saturating_add(Span::std_days(12));
        let rows = falls(
            &advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"),
            COLD,
        );
        for pid in &ids[..5] {
            let expected = clock
                .days_between(start.now, until)
                .map(|(d, t)| (LocalDay(d.0 - 1), t))
                .find(|(d, _)| {
                    let f = day_of(&start, &or, site_a(), *d).expect("facts");
                    let rate =
                        400.0 * f.crowd * IllnessSeason::Cold.factor(f.air(&or).expect("air"));
                    stream(start.seed, D_ILL)
                        .sub("first")
                        .sub(*pid)
                        .sub(COLD)
                        .unit(d.0)
                        < chance(rate, f.day_min)
                });
            let first = rows
                .iter()
                .filter(|(who, _)| who == pid)
                .map(|(_, t)| *t)
                .min();
            assert_eq!(first, expected.map(|(_, t)| t), "{pid:?}");
        }
        assert!(
            rows.iter().any(|(who, _)| ids[..5].contains(who)),
            "a rate of one a day has cases in twelve days"
        );

        only(&mut or, COLD, 0.0, 0.0);
        let mut st = start.clone();
        assert!(falls(
            &advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"),
            COLD
        )
        .is_empty());

        // One of them ill: at the next tick of a sure contagion everybody in the room is.
        only(&mut or, COLD, 0.0, 1.0);
        let mut st = start.clone();
        let t = st.now;
        assert_eq!(
            give(&mut st, &or, ids[0], IllnessId::named(COLD), Some(false), t).len(),
            1
        );
        let until = t.saturating_add(Span::std_days(1));
        let rows = falls(
            &advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"),
            COLD,
        );
        let who: BTreeSet<PersonId> = rows.iter().map(|(p, _)| *p).collect();
        assert_eq!(who, ids[1..5].iter().copied().collect::<BTreeSet<_>>());
    }

    #[test]
    fn folded_or_daily_the_same_first_cases() {
        let mut or = oracles(true);
        only(&mut or, COLD, 12.0, 0.0);
        let (start, _) = village(43, &or);
        let t = start.now;
        let run = |max_catchup_days: u32, cuts: &[i64]| {
            let mut or = oracles(true);
            only(&mut or, COLD, 12.0, 0.0);
            or.cfg.max_catchup_days = max_catchup_days;
            let mut st = start.clone();
            let mut rows = BTreeSet::new();
            for d in cuts {
                let until = t.saturating_add(Span::std_days(*d));
                rows.extend(falls(&fold_timed(&mut st, &or, until), COLD));
                rows.extend(falls(
                    &advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"),
                    COLD,
                ));
            }
            rows
        };
        let daily = run(400, &[120]);
        assert!(!daily.is_empty());
        assert_eq!(run(5, &[120]), daily);
        assert_eq!(run(5, &[47, 120]), daily);
    }

    /// Who is in a scene gives and takes the illnesses of his place; his body is not moved.
    #[test]
    fn a_scene_does_not_stop_the_cold() {
        let mut or = oracles(true);
        only(&mut or, COLD, 0.0, 1.0);
        for carrier_held in [true, false] {
            let (mut st, ids) = village(44, &or);
            let (carrier, mate) = (ids[0], ids[1]);
            for id in &ids[2..5] {
                st.whereabouts
                    .relocate(ActorId::Person(*id), PlaceId(902), None, st.now);
            }
            let t = st.now;
            assert_eq!(
                give(
                    &mut st,
                    &or,
                    carrier,
                    IllnessId::named(COLD),
                    Some(false),
                    t
                )
                .len(),
                1
            );
            let held = if carrier_held { carrier } else { mate };
            st.people.get_mut(held).expect("held").scene_held = Some(we_core::id::SceneId(1));
            let mut out = Vec::new();
            take_ill(
                &mut st,
                &or,
                site_a(),
                t.saturating_add(Span::std_days(1)),
                false,
                &mut out,
            );
            assert!(out.iter().any(|e| matches!(e, SimEvent::FellIll { who, illness } if *who == mate && illness == COLD)), "{carrier_held}: {out:?}");
            assert_eq!(st.person(held).expect("held").cursor, t);
        }
    }

    #[test]
    fn foul_water_is_foul_for_everybody_on_that_day() {
        let mut or = oracles(true);
        only(&mut or, COLD, 0.0, 0.0);
        let (mut st, _) = village(45, &or);
        let days = |st: &WorldState, or: &WorldOracles| {
            (0..200)
                .filter(|d| {
                    water_fouled(st, or, site_b(), st.now.saturating_add(Span::std_days(*d)))
                        .is_some()
                })
                .count()
        };
        assert_eq!(days(&st, &or), 0, "switched off");
        or.cfg.foul_days_per_year = 1e6;
        assert_eq!(days(&st, &or), 200);
        let clock = st.site(site_b()).expect("site b").clock(st.epoch);
        let day = clock.local(st.now).day;
        for h in 0..24 {
            let at = clock.day_start(day).saturating_add(Span::hours(h));
            assert_eq!(water_fouled(&st, &or, site_b(), at), Some(day.0));
        }
        st.sites.get_mut(site_b()).expect("site b").tech = TechTier::Modern;
        assert_eq!(days(&st, &or), 0, "treated water");
        // No weather, no season: a gap, not a guess.
        or.weather = None;
        st.sites.get_mut(site_b()).expect("site b").tech = TechTier::DEFAULT;
        assert_eq!(days(&st, &or), 0);
        let (mut out, at) = (Vec::new(), st.now.saturating_add(Span::std_days(1)));
        take_ill(&mut st, &or, site_b(), at, true, &mut out);
        assert!(
            matches!(&out[..], [SimEvent::Gap { code }] if code.starts_with("sim.illness.no_weather")),
            "{out:?}"
        );
    }

    /// A severe pandemic fever kills about 95 of 100, none of them before it breaks out; a mild one nobody.
    #[test]
    fn the_given_illness_kills() {
        let mut or = oracles(true);
        only(&mut or, COLD, 0.0, 0.0);
        let fever = IllnessId::named("pandemic_fever");
        let (mut start, _) = village(46, &or);
        let mut sick = Vec::new();
        for i in 0..200 {
            let mut init = PersonInit::new(format!("sick{i}"), site_b());
            init.age = Some(30.0);
            sick.push(start.add_person(&or, init).expect("person").0);
        }
        for id in &sick {
            start.people.get_mut(*id).expect("sick").core.dies = Instant::MAX;
        }
        let t = start.now;
        for severe in [true, false] {
            let mut st = start.clone();
            for id in &sick {
                let rows = give(&mut st, &or, *id, fever, Some(severe), t);
                assert!(
                    matches!(&rows[..], [SimEvent::FellIll { illness, .. }] if illness == "pandemic_fever"),
                    "{rows:?}"
                );
                assert!(
                    give(&mut st, &or, *id, fever, Some(severe), t).is_empty(),
                    "he has it already"
                );
            }
            let dead = |st: &WorldState| {
                sick.iter()
                    .filter(|id| !st.person(**id).expect("sick").core.alive)
                    .count()
            };
            advance_timed(
                &mut st,
                &or,
                &mut NoExecutor,
                t.saturating_add(Span::std_days(2)),
            )
            .expect("advance");
            assert_eq!(dead(&st), 0);
            advance_timed(
                &mut st,
                &or,
                &mut NoExecutor,
                t.saturating_add(Span::std_days(20)),
            )
            .expect("advance");
            let n = dead(&st);
            assert!(
                if severe {
                    (180..=198).contains(&n)
                } else {
                    n == 0
                },
                "{severe}: {n}"
            );
        }
    }
}
