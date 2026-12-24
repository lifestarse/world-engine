//! Vital events of daily life \[NEW\] (round-1 integration): births, birthdays and the day's
//! weather at a site. All three run as daily systems at the local-day boundary; every draw is
//! keyed by (person, local day), so the outcome does not depend on how an advance is split.
//! Days folded into a rollup have no vital events: the population count of a folded site grows
//! in closed form (`daily::grow_population`).
use crate::det::{stream, D_VITAL};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{Origin, PersonInit, Relation, WorldState};
use std::collections::BTreeMap;
use we_contracts::scales::Sex;
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::time::{Instant, LocalDay, Span, MINUTES_PER_YEAR};

/// Fertile age range of a woman in standard years \[NEW\] \[unverified\] (human; other species use
/// the same range until the life model hands out its own).
pub const FERTILE_FROM_Y: f64 = 16.0;
pub const FERTILE_TO_Y: f64 = 45.0;
/// Births per partnered fertile woman per standard year \[NEW\] \[unverified\]: natural marital
/// fertility of pre-industrial populations is about 0.25-0.45 (Henry 1961), 0.3 here.
pub const BIRTHS_PER_WOMAN_YEAR: f64 = 0.3;
/// Shortest interval between two births of one mother, standard days \[NEW\] \[unverified\].
pub const BIRTH_GAP_DAYS: i64 = 330;

/// Whole standard years lived at `at` (0 before birth).
pub fn whole_years(born: Instant, at: Instant) -> i64 {
    at.since(born).as_minutes_floor().max(0) / MINUTES_PER_YEAR
}

/// The partner of a woman inside her household: the head when she is the head's partner, or
/// the head's partner when she is the head. Alive and living at the same site.
pub fn partner_of(st: &WorldState, pid: PersonId) -> Option<PersonId> {
    let p = st.people.get(pid)?;
    let ok = |x: PersonId| st.people.get(x).is_some_and(|o| o.core.alive && o.core.site == p.core.site);
    match (p.core.relation, p.core.head) {
        (Some(r), Some(h)) if r.is_partner() && h != pid => ok(h).then_some(h),
        _ => st.people.iter().find(|(id, o)| *id != pid && o.core.alive && o.core.site == p.core.site && o.core.head == Some(pid) && o.core.relation.is_some_and(Relation::is_partner)).map(|(id, _)| id),
    }
}

/// Generations of kin a name looks through (the parents' given names and the grandparents'
/// namesakes, s05 8.5).
const NAME_DEPTH: u8 = 2;
/// Steps followed up a patriline or matriline to its root ancestor.
const LINE_DEPTH: usize = 64;

fn name_sex(sex: Sex) -> we_names::Sex {
    match sex {
        Sex::Female => we_names::Sex::F,
        Sex::Male => we_names::Sex::M,
    }
}

/// The line key of a person (s05 8.5): the root ancestor reached through fathers (patriline) or
/// mothers (matriline). A person with no known parent on that side heads their own line, which is
/// the names service's fallback `Family(own id)`, so a root and their descendants share one name.
fn line_of(st: &WorldState, mut pid: PersonId, by_father: bool) -> we_names::NameKey {
    for _ in 0..LINE_DEPTH {
        let up = st.people.get(pid).and_then(|p| if by_father { p.core.father } else { p.core.mother });
        match up {
            Some(u) if st.people.get(u).is_some() => pid = u,
            _ => break,
        }
    }
    we_names::NameKey::Family(pid.0)
}

fn part_of(r: &we_names::NameRecord, role: we_names::PartRole) -> Option<we_names::NameDraft> {
    r.draft.parts.iter().find(|p| p.role == role).map(|p| p.draft.clone())
}

/// The given name of a record: its `Given` part, or the whole of a single-word name.
fn given_of(r: &we_names::NameRecord) -> we_names::NameDraft {
    part_of(r, we_names::PartRole::Given).unwrap_or_else(|| r.draft.clone())
}

/// The kin-aware request for a person (s05 B3, 8.5): father's and mother's lines and given names
/// from the kin graph, the grandparents as namesakes (in kin order: father's father, father's
/// mother, mother's father, mother's mother), and the spouse's family name when partnered.
fn name_request(st: &WorldState, or: &WorldOracles, lang: we_names::LanguageId, pid: PersonId, sex: Sex, depth: u8, with_spouse: bool) -> we_names::PersonNameRequest {
    let mut r = we_names::PersonNameRequest::new(lang, we_names::NameKey::person(pid), name_sex(sex));
    let Some(core) = st.people.get(pid).map(|p| &p.core) else { return r };
    if depth == 0 {
        return r;
    }
    let known = |x: Option<PersonId>| x.filter(|x| st.people.get(*x).is_some());
    let given = |x: PersonId| -> Option<we_names::NameDraft> {
        let s = st.people.get(x)?.core.sex?;
        let rec = or.names.person_name(st.names.languages(), &name_request(st, or, lang, x, s, depth - 1, false)).ok()?;
        Some(given_of(&rec))
    };
    let (father, mother) = (known(core.father), known(core.mother));
    if let Some(f) = father {
        r.father_line = Some(line_of(st, f, true));
        r.father_given = given(f);
    }
    if let Some(m) = mother {
        r.mother_line = Some(line_of(st, m, false));
        r.mother_given = given(m);
    }
    for parent in [father, mother].into_iter().flatten() {
        let pc = st.people.get(parent).map(|p| (p.core.father, p.core.mother));
        for g in pc.into_iter().flat_map(|(a, b)| [a, b]).flatten() {
            if let Some(d) = known(Some(g)).and_then(given) {
                r.namesakes.push(d);
            }
        }
    }
    if with_spouse {
        if let Some(sp) = partner_of(st, pid) {
            if let Some(s) = st.people.get(sp).and_then(|p| p.core.sex) {
                let rec = or.names.person_name(st.names.languages(), &name_request(st, or, lang, sp, s, depth, false)).ok();
                r.spouse_family = rec.as_ref().and_then(|x| part_of(x, we_names::PartRole::Family));
                r.married = r.spouse_family.is_some();
            }
        }
    }
    r
}

/// A generated person name in the language of a site; None when the names service refuses.
/// Kin-aware (s05 B3, 8.5, through `NameService::person_name`): the surname follows the line of the
/// real parents, a patronymic or matronymic is made from the parent's given name, a wife takes or
/// keeps her husband's family name by the convention, a grandparent may be a namesake, and no two
/// living siblings share a given name (`person_names_unique` in id order, s05 8.6). The language is
/// the site's base language (a site does not record a history-split daughter).
pub fn person_name(st: &WorldState, or: &WorldOracles, site: SiteId, pid: PersonId, sex: Sex) -> Option<String> {
    name_record(st, or, site, pid, sex).map(|r| r.display().to_string())
}

/// The name record behind `person_name`.
pub(crate) fn name_record(st: &WorldState, or: &WorldOracles, site: SiteId, pid: PersonId, sex: Sex) -> Option<std::sync::Arc<we_names::NameRecord>> {
    let lang = we_names::LanguageId::base(st.seed, st.sites.get(site).and_then(|s| s.name_lang).unwrap_or(0));
    let core = &st.people.get(pid)?.core;
    // Siblings: the living children of the same mother (else of the same father), and this person.
    let kin_of = |o: &crate::state::PersonCore| match (core.mother, core.father) {
        (Some(m), _) => o.mother == Some(m),
        (None, Some(f)) => o.father == Some(f),
        _ => false,
    };
    let mut group: Vec<(PersonId, Sex)> = st.people.iter().filter(|(id, o)| *id != pid && o.core.alive && kin_of(&o.core)).filter_map(|(id, o)| o.core.sex.map(|s| (id, s))).collect();
    group.push((pid, sex));
    group.sort_by_key(|(id, _)| *id);
    let reqs: Vec<we_names::PersonNameRequest> = group.iter().map(|(id, s)| name_request(st, or, lang, *id, *s, NAME_DEPTH, true)).collect();
    let recs = or.names.person_names_unique(st.names.languages(), &reqs).ok()?;
    let i = group.iter().position(|(id, _)| *id == pid)?;
    recs.get(i).cloned()
}

/// Births of the local day `day` of `site` that ended at `at`: every partnered fertile woman
/// draws once per day, keyed by (mother, day). The child joins the mother's household at age 0.
pub fn births(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(day_min) = st.sites.get(site).map(|s| s.day_min) else { return out };
    let p_day = BIRTHS_PER_WOMAN_YEAR * f64::from(day_min) / MINUTES_PER_YEAR as f64;
    // Latest birth per mother (for the birth interval).
    let mut last: BTreeMap<PersonId, Instant> = BTreeMap::new();
    for (_, p) in st.people.iter() {
        if let Some(m) = p.core.mother {
            let e = last.entry(m).or_insert(p.core.born);
            if p.core.born > *e {
                *e = p.core.born;
            }
        }
    }
    let gap = Span::minutes(BIRTH_GAP_DAYS * 1440);
    let mut due: Vec<(PersonId, PersonId)> = Vec::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else { continue };
        if p.core.sex != Some(Sex::Female) || p.body.is_none() || p.scene_held.is_some() {
            continue;
        }
        let age = p.core.age_years(at);
        if !(FERTILE_FROM_Y..FERTILE_TO_Y).contains(&age) {
            continue;
        }
        if last.get(&pid).is_some_and(|t| at.since(*t) < gap) {
            continue;
        }
        let Some(father) = partner_of(st, pid) else { continue };
        if stream(st.seed, D_VITAL).sub(pid).sub(day.0).unit("birth") < p_day {
            due.push((pid, father));
        }
    }
    for (mother, father) in due {
        let Some(m) = st.people.get(mother) else { continue };
        let sex = if stream(st.seed, D_VITAL).sub(mother).sub(day.0).unit("sex") < 0.5 { Sex::Female } else { Sex::Male };
        let head = match (m.core.relation, m.core.head) {
            (Some(r), Some(h)) if r.is_partner() => h,
            _ => mother,
        };
        let (address, home, species) = (m.ext.address.clone(), m.ext.home, m.core.species);
        let (m_nat, f_nat) = (m.core.natural.clone(), st.people.get(father).map(|f| f.core.natural.clone()));
        let (province, lang) = st.sites.get(site).map(|s| (s.province, s.lang)).unwrap_or((None, None));
        let mut init = PersonInit::new(format!("born.{}.{}", mother.0, day.0), site);
        init.relation = Some(if sex == Sex::Female { Relation::Daughter } else { Relation::Son });
        init.head = Some(head);
        init.age = Some(0.0);
        init.sex = Some(sex);
        init.species = species;
        init.mother = Some(mother);
        init.father = Some(father);
        let who = match st.add_person_at(or, init, at) {
            Ok((who, ev)) => {
                out.extend(ev.into_iter().filter(|e| !matches!(e, SimEvent::Materialised { .. })));
                who
            }
            Err(e) => {
                out.extend(st.gap("sim.vital.birth", format!("{mother:?}:{e}")));
                continue;
            }
        };
        // The kin graph is recorded by add_person_at, so the name sees the real parents.
        let name = person_name(st, or, site, who, sex);
        let place = st.whereabouts.place_of(ActorId::Person(mother));
        if let Some(c) = st.people.get_mut(who) {
            c.core.name = name.clone();
            c.core.origin = Some(Origin { parents: [m_nat, f_nat.unwrap_or_else(|| format!("anc:{}:f", c.core.natural))], born_province: province, born_site: Some(site), native: lang.into_iter().collect() });
            c.ext.address = address;
            c.ext.home = home;
        }
        if let Some(pl) = place {
            let _ = st.whereabouts.place(ActorId::Person(who), pl, None, None);
        }
        out.push(SimEvent::PersonBorn { who, mother, father: Some(father), site, sex, name });
    }
    out
}

/// Birthdays that fell into the local day ending at `at` (a day of `day_min` minutes).
pub fn birthdays(st: &WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    let Some(day_min) = st.sites.get(site).map(|s| s.day_min) else { return Vec::new() };
    let start = at.saturating_add(Span::minutes(-i64::from(day_min)));
    let mut out = Vec::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else { continue };
        let (a, b) = (whole_years(p.core.born, start), whole_years(p.core.born, at));
        if b > a && p.core.born <= start {
            out.push(SimEvent::Birthday { who: pid, age: b.clamp(0, i64::from(u32::MAX)) as u32 });
        }
    }
    out
}

/// Wind of a gale and of a storm, m/s (Beaufort 8 and 10).
pub const GALE_M_S: f64 = 17.2;
pub const STORM_M_S: f64 = 24.5;
/// Precipitation that counts as falling at all and as heavy, mm/h (WMO: light rain is below 2.5).
pub const WET_MM_H: f64 = 0.1;
pub const HEAVY_MM_H: f64 = 2.5;

/// Weather class of a day from its samples \[NEW\]: storm, gale, snow, heavy_rain, rain,
/// overcast, cloudy or clear (the strongest applicable one, in that order). `rain` and `snow` are
/// the parts of the day's wettest sample (`sky::rain_and_snow`), mm/h water equivalent: it is a day
/// of snow when at least half of that was snow (the class has no sleet).
pub fn sky_class(wind_max: f64, rain: f64, snow: f64, cloud_mean: f64) -> &'static str {
    let precip = rain + snow;
    if wind_max >= STORM_M_S {
        "storm"
    } else if wind_max >= GALE_M_S {
        "gale"
    } else if precip >= WET_MM_H && snow >= rain {
        "snow"
    } else if precip >= HEAVY_MM_H {
        "heavy_rain"
    } else if precip >= WET_MM_H {
        "rain"
    } else if cloud_mean >= 0.8 {
        "overcast"
    } else if cloud_mean >= 0.4 {
        "cloudy"
    } else {
        "clear"
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// The weather of the local day that ended at `at`, from four samples a quarter of a day apart.
/// Reported when its class differs from the class of the day before. No weather oracle: nothing
/// (the body system already records that gap).
pub fn weather_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let Some(s) = st.sites.get(site) else { return Vec::new() };
    let Some(wx) = or.weather.as_ref() else { return Vec::new() };
    let (lat, lon, day_min) = (s.lat, s.lon, i64::from(s.day_min));
    let mut rows = Vec::new();
    for k in 0..4i64 {
        let t = at.saturating_add(Span::minutes(-day_min + k * day_min / 4));
        if let Some(w) = wx.at(lat, lon, t) {
            rows.push(w);
        }
    }
    if rows.is_empty() {
        return Vec::new();
    }
    let n = rows.len() as f64;
    let t_min = rows.iter().map(|w| w.air_c).fold(f64::INFINITY, f64::min);
    let t_max = rows.iter().map(|w| w.air_c).fold(f64::NEG_INFINITY, f64::max);
    let wind = rows.iter().map(|w| w.wind_m_s).fold(0.0, f64::max);
    // The parts of the wettest sample; the earliest of equally wet ones.
    let (rain, snow) = rows.iter().map(crate::sky::rain_and_snow).fold((0.0, 0.0), |a, b| if b.0 + b.1 > a.0 + a.1 { b } else { a });
    let cloud = rows.iter().map(|w| w.cloud).sum::<f64>() / n;
    let sky = sky_class(wind, rain, snow, cloud).to_string();
    let was = s.weather_last.clone();
    if was.as_deref() == Some(sky.as_str()) {
        return Vec::new();
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.weather_last = Some(sky.clone());
    }
    vec![SimEvent::Weather { site, day, sky, was, air_c: (round1(t_min), round1(t_max)), wind_m_s: round1(wind), precip_mm_h: round1(rain + snow) }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracles::{WeatherOracle, WeatherSample};
    use crate::state::SiteState;
    use std::sync::Arc;
    use we_core::id::{CellId, WorldSeed};

    #[test]
    fn sky_classes_follow_the_strongest_sign() {
        assert_eq!(sky_class(30.0, 5.0, 0.0, 1.0), "storm");
        assert_eq!(sky_class(18.0, 0.0, 5.0, 1.0), "gale");
        assert_eq!(sky_class(2.0, 0.0, 0.4, 1.0), "snow");
        assert_eq!(sky_class(2.0, 0.0, 3.0, 1.0), "snow");
        assert_eq!(sky_class(2.0, 1.0, 1.0, 1.0), "snow");
        assert_eq!(sky_class(2.0, 3.0, 0.0, 1.0), "heavy_rain");
        assert_eq!(sky_class(2.0, 2.0, 1.0, 1.0), "heavy_rain");
        assert_eq!(sky_class(2.0, 0.4, 0.0, 1.0), "rain");
        assert_eq!(sky_class(2.0, 0.0, 0.0, 0.9), "overcast");
        assert_eq!(sky_class(2.0, 0.0, 0.0, 0.5), "cloudy");
        assert_eq!(sky_class(2.0, 0.0, 0.0, 0.1), "clear");
    }

    /// The four quarters of the local day that begins at `start`: (air C, precipitation, its snow part).
    struct Quarters {
        start: Instant,
        rows: [(f64, f64, f64); 4],
    }
    impl WeatherOracle for Quarters {
        fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
            let k = usize::try_from(at.since(self.start).as_minutes_floor() / 360).ok()?;
            let &(air_c, precip_mm_h, snow_mm_h) = self.rows.get(k)?;
            Some(WeatherSample { air_c, rh: 0.8, wind_m_s: 3.0, cloud: 0.5, precip_mm_h, snow_mm_h })
        }
    }

    #[test]
    fn the_wettest_sample_decides_between_rain_and_snow_not_the_mean_air() {
        let dry = |air_c: f64| (air_c, 0.0, 0.0);
        for (rows, want_sky, want_precip) in [
            // Snow in the frost of a day with a mean of 2 C.
            ([(-2.0, 1.0, 1.0), dry(2.0), dry(6.0), dry(2.0)], "snow", 1.0),
            // The same from a sample that gives no split.
            ([(-2.0, 1.0, 0.0), dry(2.0), dry(6.0), dry(2.0)], "snow", 1.0),
            // Rain at 3 C on a day with a mean of 0.4 C.
            ([dry(-1.0), dry(-0.2), (3.0, 1.0, 0.0), dry(-0.2)], "rain", 1.0),
            // Little snow does not name a day of heavy rain, nor drizzle a day of snow.
            ([(-2.0, 0.5, 0.5), dry(2.0), (6.0, 3.0, 0.0), dry(2.0)], "heavy_rain", 3.0),
            ([(-2.0, 2.0, 2.0), dry(2.0), (6.0, 0.5, 0.0), dry(2.0)], "snow", 2.0),
            // Wet snow above freezing: the larger part decides.
            ([dry(1.0), (1.0, 2.0, 1.2), dry(1.0), dry(1.0)], "snow", 2.0),
            ([dry(1.0), (1.0, 2.0, 0.8), dry(1.0), dry(1.0)], "rain", 2.0),
            ([dry(-2.0), dry(-2.0), dry(-2.0), dry(-2.0)], "cloudy", 0.0),
        ] {
            let start = Instant::at_minute(10_000);
            let at = start.saturating_add(Span::minutes(1440));
            let site = SiteId { cell: CellId(7), nth: 0 };
            let mut st = WorldState::new(WorldSeed(1), at);
            st.add_site(SiteState::new(site, 45.0, 10.0, at));
            let mut or = WorldOracles::bare();
            or.weather = Some(Arc::new(Quarters { start, rows }));
            let ev = weather_day(&mut st, &or, site, LocalDay(6), at);
            let [SimEvent::Weather { sky, precip_mm_h, .. }] = ev.as_slice() else { panic!("one weather event for {rows:?}: {ev:?}") };
            assert_eq!((sky.as_str(), *precip_mm_h), (want_sky, want_precip), "{rows:?}");
        }
    }

    #[test]
    fn whole_years_count_completed_years_only() {
        let born = Instant::at_minute(1000);
        assert_eq!(whole_years(born, Instant::at_minute(999)), 0);
        assert_eq!(whole_years(born, Instant::at_minute(1000 + MINUTES_PER_YEAR - 1)), 0);
        assert_eq!(whole_years(born, Instant::at_minute(1000 + MINUTES_PER_YEAR)), 1);
        assert_eq!(whole_years(born, Instant::at_minute(1000 + 30 * MINUTES_PER_YEAR + 5)), 30);
    }
}
