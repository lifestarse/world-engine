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

/// A generated person name in the language of a site; None when the names service refuses.
pub fn person_name(st: &WorldState, or: &WorldOracles, site: SiteId, pid: PersonId, sex: Sex) -> Option<String> {
    let lang = st.sites.get(site).and_then(|s| s.name_lang).unwrap_or(0);
    let nsex = match sex {
        Sex::Female => we_names::Sex::F,
        Sex::Male => we_names::Sex::M,
    };
    let req = we_names::NameRequest::person(we_names::LanguageId::base(st.seed, lang), we_names::NameKey::person(pid), nsex);
    or.names.make(&req).ok().map(|r| r.display().to_string())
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
        let name = person_name(st, or, site, who, sex);
        let place = st.whereabouts.place_of(ActorId::Person(mother));
        if let Some(c) = st.people.get_mut(who) {
            c.core.mother = Some(mother);
            c.core.father = Some(father);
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
/// overcast, cloudy or clear (the strongest applicable one, in that order).
pub fn sky_class(t_mean_c: f64, wind_max: f64, precip_max: f64, cloud_mean: f64) -> &'static str {
    if wind_max >= STORM_M_S {
        "storm"
    } else if wind_max >= GALE_M_S {
        "gale"
    } else if precip_max >= WET_MM_H && t_mean_c <= 0.5 {
        "snow"
    } else if precip_max >= HEAVY_MM_H {
        "heavy_rain"
    } else if precip_max >= WET_MM_H {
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
    let t_mean = rows.iter().map(|w| w.air_c).sum::<f64>() / n;
    let wind = rows.iter().map(|w| w.wind_m_s).fold(0.0, f64::max);
    let precip = rows.iter().map(|w| w.precip_mm_h).fold(0.0, f64::max);
    let cloud = rows.iter().map(|w| w.cloud).sum::<f64>() / n;
    let sky = sky_class(t_mean, wind, precip, cloud).to_string();
    let was = s.weather_last.clone();
    if was.as_deref() == Some(sky.as_str()) {
        return Vec::new();
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.weather_last = Some(sky.clone());
    }
    vec![SimEvent::Weather { site, day, sky, was, air_c: (round1(t_min), round1(t_max)), wind_m_s: round1(wind), precip_mm_h: round1(precip) }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sky_classes_follow_the_strongest_sign() {
        assert_eq!(sky_class(10.0, 30.0, 5.0, 1.0), "storm");
        assert_eq!(sky_class(10.0, 18.0, 5.0, 1.0), "gale");
        assert_eq!(sky_class(-3.0, 2.0, 0.4, 1.0), "snow");
        assert_eq!(sky_class(12.0, 2.0, 3.0, 1.0), "heavy_rain");
        assert_eq!(sky_class(12.0, 2.0, 0.4, 1.0), "rain");
        assert_eq!(sky_class(12.0, 2.0, 0.0, 0.9), "overcast");
        assert_eq!(sky_class(12.0, 2.0, 0.0, 0.5), "cloudy");
        assert_eq!(sky_class(12.0, 2.0, 0.0, 0.1), "clear");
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
