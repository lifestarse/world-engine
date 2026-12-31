//! Who falls ill in a settlement \[NEW\]. The law is `we_body::contagion`, one for all: here a settlement asks it once a local
//! day (`take_ill`), for its nameless people as a crowd and for each followed one by what he met of the germ, and a far one
//! once a stretch (`far_years`). Nobody falls ill from nothing: the germ comes from the sick of the place, from the strangers
//! of the land around, from the herds and the wild beasts, or out of the water these foul. The course of an illness is the
//! body's (`we_body::illness`).
use crate::det::{stream, D_ILL};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::contagion::{self as law, Abroad, Crowd, Held};
use we_body::illness::{IllnessSpec, FOOD_POISONING};
use we_body::needs::THRIFT_MOST;
use we_body::params::BodyParams;
use we_body::types::IllnessId;
use we_contracts::genesis::TechTier;
use we_core::id::{PersonId, SiteId, WorldSeed};
use we_core::rng::Stream;
use we_core::time::{Instant, LocalDay, Span, STD_YEAR_MIN};

/// People of the place a common one of the land lives in \[A\].
const LAND_PLACE: f64 = 500.0;
/// What the hungriest body has left of its strength against a germ \[A\]: a half.
const HUNGRY_STRENGTH: f64 = 0.5;

/// \[NEW\] What a settlement remembers of the germs, and what its people live among.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sickness {
    /// Its nameless people, by germ. Empty = not begun.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub held: BTreeMap<IllnessId, Held>,
    /// The people of its country as one crowd, by germ, up to the timeline year `land_year`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub land: BTreeMap<IllnessId, Held>,
    /// Share of them who were ill in that year: what the strangers bring.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub land_ill: BTreeMap<IllnessId, f64>,
    pub land_year: i64,
    /// Part of the young who caught it in a year before the world began, by germ that leaves a safety for life.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub childhood: BTreeMap<IllnessId, f64>,
    /// The last local day counted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub day: Option<i64>,
    /// Local days on which the well of the place was foul or will be: the last few.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub foul: Vec<i64>,
    /// Living beasts its followed people keep (told by the facade with every day of the herds).
    pub beasts: f64,
    /// \[NEW\] How many times as many of its beasts, and of the wild ones around, carry a germ now as on a mean day, by germ
    /// (`wild::live`). One that is not named goes round there as always.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub herds: BTreeMap<IllnessId, f64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub wilds: BTreeMap<IllnessId, f64>,
}

impl Sickness {
    pub fn is_empty(&self) -> bool {
        *self == Sickness::default()
    }
    /// What the people live among, as one germ finds it: beasts that do not carry it give it to nobody.
    fn among(&self, crowd: &Crowd, id: IllnessId) -> Crowd {
        let of = |m: &BTreeMap<IllnessId, f64>| m.get(&id).copied().unwrap_or(1.0);
        Crowd {
            beasts: crowd.beasts * of(&self.herds),
            wild: crowd.wild * of(&self.wilds),
            ..*crowd
        }
    }
    fn abroad(&self, id: IllnessId) -> Abroad {
        Abroad {
            ill: self.land_ill.get(&id).copied().unwrap_or(0.0),
            held: self.land.get(&id).is_some_and(|h| h.ill > 0.0),
        }
    }
}

/// The germs that go round.
fn germs(p: &BodyParams) -> impl Iterator<Item = (IllnessId, &IllnessSpec)> {
    p.illnesses
        .iter()
        .filter(|(_, s)| s.goes_round())
        .map(|(id, s)| (*id, s))
}

/// What the people of a site are to a germ at `at`. None: no such site, or nobody has counted its people.
fn crowd_of(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    air_c: Option<f64>,
) -> Option<Crowd> {
    let s = st.sites.get(site)?;
    let people = crate::daily::people_at(st, or, site, at)?;
    let (mut named, mut thrift) = (0.0, 0.0);
    for p in (st.people.living().map(|(_, p)| p)).filter(|p| p.core.alive && p.is_at(site)) {
        named += 1.0;
        thrift += (p.body.as_ref()).map_or(0.0, |b| b.needs.reserves.thrift());
    }
    let wild = s.wild.as_ref().map_or(0.0, |w| {
        crate::wild::game(w, crate::wild::people_near(s), false)
            .values()
            .map(|k| k.per_km2 * k.card.warm)
            .sum::<f64>()
    });
    let each = |x: f64| if named > 0.0 { x / named } else { 0.0 };
    Some(Crowd {
        people: people as f64,
        place: people as f64,
        births: we_society::people::births_deaths(we_society::people::even_fed()).0,
        visits: law::VISITS_YEAR,
        // The nameless keep as many as those who are followed.
        beasts: each(s.sick.beasts),
        wild: wild * law::TRODDEN_KM2,
        air_c,
        strength: 1.0 - (1.0 - HUNGRY_STRENGTH) * each(thrift) / THRIFT_MOST,
        clean_water: s.tech >= TechTier::Modern,
    })
}

/// The dice of a germ at a place and time.
fn dice(root: Stream, id: IllnessId) -> impl FnMut() -> f64 {
    let (s, mut k) = (root.sub(id), 0u64);
    move || {
        k += 1;
        s.unit_at(k)
    }
}

/// The people of the country of a site live on to the year of `at` with their germs, the same for every site of it. A site
/// that has not begun begins here: who can hold a germ has held it before the world began.
fn land_lives(st: &mut WorldState, or: &WorldOracles, site: SiteId, crowd: &Crowd, at: Instant) {
    let (year, seed) = (at.year(), st.seed);
    let Some(s) = st.sites.get(site) else { return };
    let begins = s.sick.held.is_empty();
    if !begins && s.sick.land_year >= year {
        return;
    }
    let polity = s.polity;
    let people = polity
        .and_then(|c| or.polity_facts(c, year).ok())
        .map_or(0.0, |f| f.population as f64);
    let land = Crowd {
        people,
        place: LAND_PLACE,
        air_c: None,
        ..*crowd
    };
    let Some(sick) = st.sites.get_mut(site).map(|s| &mut s.sick) else {
        return;
    };
    if begins {
        for (id, spec) in germs(&or.body) {
            let of_land = Held::settled(spec, &land, Abroad::default());
            sick.land.insert(id, of_land);
            sick.land_ill.insert(id, of_land.ill / people.max(1.0));
            let mine = Held::settled(spec, crowd, sick.abroad(id));
            sick.held.insert(id, mine);
            if spec.immunity_days.is_none() && mine.safe > 0.0 {
                let r = law::r0(
                    spec,
                    &Crowd {
                        air_c: None,
                        ..*crowd
                    },
                );
                sick.childhood.insert(id, crowd.births * (r - 1.0));
            }
        }
    } else if people >= 1.0 {
        let root = stream(seed, D_ILL)
            .sub("land")
            .sub(polity.map_or(0, |c| c.0))
            .sub(year);
        let tolls = law::years_of_all(
            &or.body.illnesses,
            &land,
            |_| Abroad::default(),
            &mut sick.land,
            (year - sick.land_year) as f64,
            |name, k| root.sub(name).unit(k),
        );
        sick.land_ill = (tolls.into_iter())
            .map(|(id, t)| (id, t.ill / people))
            .collect();
    }
    sick.land_year = year;
}

/// The local day index at `at` when the well of the site is foul on that day: everybody who drinks there that day drinks the
/// same water. The day before decided it, by who carried a germ of the water then (`take_ill`).
pub fn water_fouled(st: &WorldState, site: SiteId, at: Instant) -> Option<i64> {
    let s = st.sites.get(site)?;
    let day = s.clock(st.epoch).local(at).day.0;
    s.sick.foul.contains(&day).then_some(day)
}

/// The name of an illness: the one its events carry.
pub fn name_of(id: IllnessId, p: &BodyParams) -> String {
    match p.illnesses.get(&id) {
        Some(s) => s.name.clone(),
        None if id == IllnessId::named(FOOD_POISONING) => FOOD_POISONING.to_string(),
        None => format!("{id:?}"),
    }
}

/// One local day of the germs at a site, that which ends at `at`. The nameless live it as a crowd (`contagion::day`); each
/// followed resident meets the ill he was with, by the time they were together, the nameless ill, the strangers and the
/// beasts, and rolls once a germ. On a folded day nobody lives in his body he drinks of the well here. It runs before the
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
    let (day, day_min) = (s.clock(st.epoch).local(within).day, s.day_min());
    let start = s.clock(st.epoch).day_start(day);
    let since = at.saturating_add(-s.local_day.len);
    // Mean outside air of the day before.
    let air = crate::sky::day_air(or, s.lat, s.lon, day_min, start);
    if air.is_none() {
        out.extend(st.gap("sim.illness.no_weather", format!("{site:?}")));
    }
    let crowd = air.and_then(|c| crowd_of(st, or, site, start, Some(c)));
    let foul = water_fouled(st, site, within);
    let contacts = crate::daily::illness_contacts(st, site, since, at);
    let residents = st.residents(site);
    if let Some(crowd) = &crowd {
        land_lives(st, or, site, crowd, at);
    }
    // What a sound body meets of each germ among the nameless, before their day changes them.
    let sound = crowd.map(|c| Crowd { strength: 1.0, ..c });
    let sick = st
        .sites
        .get(site)
        .map(|s| s.sick.clone())
        .unwrap_or_default();
    let met: BTreeMap<IllnessId, f64> = germs(&or.body)
        .map(|(id, spec)| {
            let ill = sick.held.get(&id).map_or(0.0, |h| h.ill);
            let met = sound.map_or(0.0, |c| {
                law::met(spec, &sick.among(&c, id), ill, sick.abroad(id))
            });
            (id, met)
        })
        .collect();
    if let Some(crowd) = &crowd {
        crowd_day(st, or, site, crowd, &residents, day, foul.is_some());
    }
    let (seed, origin) = (st.seed, st.epoch.origin);
    for pid in residents {
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
        let held = p.scene_held.is_some();
        let born = p.core.born;
        let Some(b) = p.body.as_mut().filter(|b| b.vit.alive) else {
            continue;
        };
        let with = contacts.get(&pid);
        let mut caught: Vec<IllnessId> = Vec::new();
        for (id, spec) in germs(&or.body) {
            let close: f64 = with
                .into_iter()
                .flatten()
                .filter(|(ill, _)| *ill == id)
                .map(|(_, n)| *n)
                .sum();
            let all = law::hazard(spec, close, 1.0) + met.get(&id).copied().unwrap_or(0.0);
            if !(all > 0.0) {
                continue;
            }
            if let Some(a_year) = sick.childhood.get(&id).filter(|_| born < origin) {
                if grew_up_with(seed, pid, id, origin.since(born), *a_year) {
                    b.immune.entry(id).or_insert(None);
                }
            }
            if b.expose_on(id, all, day.0, f64::from(day_min), &or.body) {
                caught.push(id);
            }
        }
        // Who lives the day in his body drinks this water in his ration.
        if let Some(d) = foul.filter(|_| folded && !held && !b.course_open(&or.body)) {
            caught.extend(b.expose_water(d, f64::from(day_min), &or.body));
        }
        out.extend(caught.into_iter().map(|id| SimEvent::FellIll {
            who: pid,
            illness: name_of(id, &or.body),
        }));
    }
}

/// Whether somebody of this age at the beginning of the world had the germ as a child, where so many of the young caught it
/// in a year.
fn grew_up_with(seed: WorldSeed, pid: PersonId, id: IllnessId, age: Span, a_year: f64) -> bool {
    let years = age.as_minutes_floor() as f64 / STD_YEAR_MIN as f64;
    let u = stream(seed, D_ILL).sub("childhood").sub(pid).unit(id);
    years > 0.0 && u < 1.0 - we_core::math::exp(-a_year * years)
}

/// The nameless of a site live the local day `day` with their germs, and the water of the next one is decided. Who dies
/// among them beyond what the life table holds is counted at the site (`SiteState::struck`).
fn crowd_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    crowd: &Crowd,
    residents: &[PersonId],
    day: LocalDay,
    foul: bool,
) {
    let mut named_ill: BTreeMap<IllnessId, f64> = BTreeMap::new();
    for b in (residents.iter()).filter_map(|p| st.people.get(*p)?.body.as_ref()) {
        for i in &b.illnesses {
            *named_ill.entry(i.id).or_default() += 1.0;
        }
    }
    let root = stream(st.seed, D_ILL).sub(site).sub(day.0);
    let Some(s) = st.sites.get_mut(site) else {
        return;
    };
    if s.sick.day.is_some_and(|d| d >= day.0) {
        return;
    }
    s.sick.day = Some(day.0);
    let days = f64::from(s.day_min()) / we_body::illness::ILL_DAY_MIN;
    let nameless = (crowd.people - residents.len() as f64).max(0.0);
    let (mut dead, mut fouled) = (0.0, false);
    for (id, spec) in germs(&or.body) {
        let (away, crowd) = (s.sick.abroad(id), &s.sick.among(crowd, id));
        let named = named_ill.get(&id).copied().unwrap_or(0.0);
        let held = s.sick.held.entry(id).or_default();
        let mut u = dice(root, id);
        let toll = law::day(spec, crowd, nameless, named, away, foul, held, days, &mut u);
        dead += toll.over();
        let chance = law::foul_chance(spec, crowd, held.ill + named, away);
        fouled |= u() < 1.0 - we_core::math::powf(1.0 - chance, days);
    }
    s.struck += dead.max(0.0) as u64;
    s.sick.foul.retain(|d| *d >= day.0 - 1);
    if fouled {
        s.sick.foul.push(day.0 + 1);
    }
}

/// \[NEW\] The germs of a site that is settled in long steps, from `from` to `at`: the same law in one step
/// (`contagion::years_of_all`). Each followed resident has the chance of the others to have been reached by those that leave
/// their mark for life; he falls ill at the end of the stretch, and his body lives the course from there.
pub(crate) fn far_years(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    from: Instant,
    at: Instant,
) -> Vec<SimEvent> {
    let years = at.since(from).as_minutes_floor() as f64 / STD_YEAR_MIN as f64;
    let Some(crowd) = crowd_of(st, or, site, from, None).filter(|_| years > 0.0) else {
        return Vec::new();
    };
    land_lives(st, or, site, &crowd, at);
    let residents = st.residents(site);
    let root = stream(st.seed, D_ILL)
        .sub(site)
        .sub("far")
        .sub(at.minute().0);
    let Some(s) = st.sites.get_mut(site) else {
        return Vec::new();
    };
    let sick = s.sick.clone();
    let tolls = law::years_of_all(
        &or.body.illnesses,
        &crowd,
        |id| sick.abroad(id),
        &mut s.sick.held,
        years,
        |name, k| root.sub(name).unit(k),
    );
    let nameless = (1.0 - residents.len() as f64 / crowd.people.max(1.0)).max(0.0);
    let dead: f64 = tolls.values().map(law::Toll::over).sum::<f64>() * nameless;
    // The part of a person is a chance.
    let part = u64::from(root.unit("part") < dead.fract());
    s.struck += dead.max(0.0) as u64 + part;
    s.sick.day = Some(s.clock(st.epoch).local(at).day.0 - 1);
    s.sick.foul.clear();
    let mut out = Vec::new();
    let (seed, origin) = (st.seed, st.epoch.origin);
    for (id, _) in germs(&or.body).filter(|(_, s)| s.immunity_days.is_none()) {
        let open = 1.0 - sick.held.get(&id).map_or(0.0, |h| h.safe);
        let cases = tolls.get(&id).map_or(0.0, |t| t.cases);
        let reached = cases / crowd.people.max(1.0) / open.max(1e-9);
        for pid in &residents {
            let had = sick.childhood.get(&id).is_some_and(|a_year| {
                let born = st.people.get(*pid).map_or(origin, |p| p.core.born);
                grew_up_with(seed, *pid, id, origin.since(born), *a_year)
            });
            if !had && root.sub(*pid).unit(id) < reached {
                out.extend(give(st, or, *pid, id, None, at));
            }
        }
    }
    out
}

/// \[NEW\] A germ comes to a site and its country with its first carrier: a stranger who falls ill there, one of the followed
/// people or of the nameless, each as likely as another. All that follows is the law of contagion.
pub(crate) fn bring(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    id: IllnessId,
    at: Instant,
) -> Vec<SimEvent> {
    let residents = st.residents(site);
    // Where nobody has counted the people there are the followed ones.
    let mut people = residents.len() as f64;
    if let Some(crowd) = crowd_of(st, or, site, at, None) {
        land_lives(st, or, site, &crowd, at);
        people = people.max(crowd.people);
    }
    let u = stream(st.seed, D_ILL)
        .sub(site)
        .sub("brought")
        .sub(id)
        .unit(at.minute().0);
    let Some(s) = st.sites.get_mut(site) else {
        return Vec::new();
    };
    s.sick.land.entry(id).or_default().ill += 1.0;
    match residents.get((u * people) as usize) {
        Some(pid) => give(st, or, *pid, id, None, at),
        None if people < 1.0 => Vec::new(),
        None => {
            s.sick.held.entry(id).or_default().ill += 1.0;
            Vec::new()
        }
    }
}

/// THE one call that gives a person an illness from outside the daily contacts (a germ brought to the place). His body
/// is brought to `at` first, so that the course starts there. No row when he is dead, has it, or is wholly safe from it.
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

    /// One germ alone, that people give each other so easily and that leaps to them out of the herds so often.
    fn only(or: &mut WorldOracles, name: &str, contagion: f64, herd_leap: f64) {
        for (_, spec) in or.body.illnesses.iter_mut() {
            let on = f64::from(u8::from(spec.name == name));
            (spec.contagion, spec.herd_leap, spec.wild_leap) =
                (contagion * on, herd_leap * on, 0.0);
        }
    }

    /// As many beasts as people live in each place.
    fn herds(st: &mut WorldState) {
        for site in [site_a(), site_b()] {
            let n = st.residents(site).len() as f64;
            st.sites.get_mut(site).expect("site").sick.beasts = n;
        }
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
    fn an_illness_has_a_name() {
        let or = oracles(false);
        assert_eq!(name_of(IllnessId::named(COLD), &or.body), COLD);
        assert_eq!(
            name_of(IllnessId::named(FOOD_POISONING), &or.body),
            FOOD_POISONING
        );
    }

    /// Nobody falls ill from nothing; out of the herds a first case comes; from a sick one it goes to who is with him.
    #[test]
    fn a_cold_comes_out_of_something_and_spreads() {
        let mut or = oracles(true);
        only(&mut or, COLD, 1e-9, 0.0);
        let (start, ids) = village(41, &or);
        let colds = |or: &WorldOracles, st: &mut WorldState, days: i64| {
            let until = st.now.saturating_add(Span::std_days(days));
            falls(
                &advance_timed(st, or, &mut NoExecutor, until).expect("advance"),
                COLD,
            )
        };
        let mut st = start.clone();
        herds(&mut st);
        assert!(colds(&or, &mut st, 12).is_empty(), "no source, no cold");
        only(&mut or, COLD, 1e-9, 0.7);
        assert!(colds(&or, &mut start.clone(), 12).is_empty(), "no beasts");
        let mut st = start.clone();
        herds(&mut st);
        assert!(!colds(&or, &mut st, 12).is_empty(), "out of the herds");

        // One of them ill: at the next tick of a sure contagion everybody in the room is.
        only(&mut or, COLD, 1.0, 0.0);
        let mut st = start.clone();
        let t = st.now;
        assert_eq!(
            give(&mut st, &or, ids[0], IllnessId::named(COLD), Some(false), t).len(),
            1
        );
        let who: BTreeSet<PersonId> = colds(&or, &mut st, 1).iter().map(|(p, _)| *p).collect();
        assert!(ids[1..5].iter().all(|id| who.contains(id)), "{who:?}");
    }

    /// Day by day or folded, the same dice at the same days: only the strength of a body may differ a little.
    #[test]
    fn folded_or_daily_the_same_first_cases() {
        let mut or = oracles(true);
        only(&mut or, COLD, 1e-9, 0.03);
        let (mut start, _) = village(43, &or);
        herds(&mut start);
        let t = start.now;
        let run = |max_catchup_days: u32, cuts: &[i64]| {
            let mut or = oracles(true);
            only(&mut or, COLD, 1e-9, 0.03);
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
        for other in [run(5, &[120]), run(5, &[47, 120])] {
            let apart = daily.symmetric_difference(&other).count();
            assert!(apart * 5 <= daily.len(), "{apart} of {}", daily.len());
        }
    }

    /// A town whose nameless are ill infects the followed ones, burns the germ up and counts its dead.
    #[test]
    fn the_nameless_live_by_the_same_law() {
        let mut or = oracles(true);
        only(&mut or, "pox", 0.05, 0.0);
        let (mut st, _) = village(47, &or);
        let pox = IllnessId::named("pox");
        let s = st.sites.get_mut(site_a()).expect("site a");
        s.population = 5000;
        s.pop_anchor = None;
        s.sick.held.insert(
            pox,
            Held {
                safe: 0.0,
                ill: 50.0,
            },
        );
        let until = st.now.saturating_add(Span::std_days(365));
        let rows = falls(
            &advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"),
            "pox",
        );
        assert!(!rows.is_empty(), "it reaches the followed");
        let s = st.site(site_a()).expect("site a");
        assert!((400..1300).contains(&s.struck), "{}", s.struck);
        assert_eq!(s.sick.held[&pox].ill, 0.0, "5000 cannot hold it");
    }

    /// Who is in a scene gives and takes the illnesses of his place; his body is not moved.
    #[test]
    fn a_scene_does_not_stop_the_cold() {
        let mut or = oracles(true);
        only(&mut or, COLD, 1.0 - 1e-9, 0.0);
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

    /// The herds foul the well for a whole day, for everybody, and never one whose water is treated.
    #[test]
    fn foul_water_is_foul_for_everybody_on_that_day() {
        let mut or = oracles(true);
        only(&mut or, "dysentery", 0.3, 1.0);
        let (mut st, _) = village(45, &or);
        herds(&mut st);
        let clock = st.site(site_b()).expect("site b").clock(st.epoch);
        let day = clock.local(st.now).day;
        let (mut out, at) = (Vec::new(), clock.day_start(LocalDay(day.0 + 1)));
        assert_eq!(water_fouled(&st, site_b(), at), None);
        let mut clean = st.clone();
        take_ill(&mut st, &or, site_b(), at, true, &mut out);
        for h in 0..24 {
            let t = at.saturating_add(Span::hours(h));
            assert_eq!(water_fouled(&st, site_b(), t), Some(day.0 + 1));
        }
        clean.sites.get_mut(site_b()).expect("site b").tech = TechTier::Modern;
        take_ill(&mut clean, &or, site_b(), at, true, &mut out);
        assert_eq!(water_fouled(&clean, site_b(), at), None, "treated water");
        // No weather, no season: a gap, not a guess.
        or.weather = None;
        let (mut out, next) = (Vec::new(), at.saturating_add(Span::std_days(1)));
        take_ill(&mut clean, &or, site_b(), next, true, &mut out);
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
            // How many die is a share of many; that nobody does shows in a few.
            let sick = if severe { &sick[..] } else { &sick[..20] };
            for id in sick {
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
