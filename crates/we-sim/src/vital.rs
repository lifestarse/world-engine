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
/// mother, mother's father, mother's mother), and the spouse's family name when partnered. A
/// relative whose own name fails is an error: a name without that part would be a wrong name.
fn name_request(st: &WorldState, or: &WorldOracles, lang: we_names::LanguageId, pid: PersonId, sex: Sex, depth: u8, with_spouse: bool) -> Result<we_names::PersonNameRequest, we_names::NameError> {
    let mut r = we_names::PersonNameRequest::new(lang, we_names::NameKey::person(pid), name_sex(sex));
    let Some(core) = st.people.get(pid).map(|p| &p.core) else { return Ok(r) };
    if depth == 0 {
        return Ok(r);
    }
    let known = |x: Option<PersonId>| x.filter(|x| st.people.get(*x).is_some());
    let given = |x: PersonId| -> Result<Option<we_names::NameDraft>, we_names::NameError> {
        let Some(s) = st.people.get(x).and_then(|p| p.core.sex) else { return Ok(None) };
        let rec = or.names.person_name(st.names.languages(), &name_request(st, or, lang, x, s, depth - 1, false)?)?;
        Ok(Some(given_of(&rec)))
    };
    let (father, mother) = (known(core.father), known(core.mother));
    if let Some(f) = father {
        r.father_line = Some(line_of(st, f, true));
        r.father_given = given(f)?;
    }
    if let Some(m) = mother {
        r.mother_line = Some(line_of(st, m, false));
        r.mother_given = given(m)?;
    }
    for parent in [father, mother].into_iter().flatten() {
        let pc = st.people.get(parent).map(|p| (p.core.father, p.core.mother));
        for g in pc.into_iter().flat_map(|(a, b)| [a, b]).flatten() {
            if let Some(g) = known(Some(g)) {
                r.namesakes.extend(given(g)?);
            }
        }
    }
    if with_spouse {
        if let Some(sp) = partner_of(st, pid) {
            if let Some(s) = st.people.get(sp).and_then(|p| p.core.sex) {
                let rec = or.names.person_name(st.names.languages(), &name_request(st, or, lang, sp, s, depth, false)?)?;
                r.spouse_family = part_of(&rec, we_names::PartRole::Family);
                r.married = r.spouse_family.is_some();
            }
        }
    }
    Ok(r)
}

/// Gap code of a person the names service could not name.
pub const NAME_GAP: &str = "sim.names.person";

/// A generated person name in the language of a site, and the gap to log when there is none. In a
/// world without names (`NameError::Disabled`) both are None; every other error leaves the person
/// unnamed together with a `NAME_GAP` that holds the person id and the error (None when the same
/// gap was reported before).
/// Kin-aware (s05 B3, 8.5, through `NameService::person_name`): the surname follows the line of the
/// real parents, a patronymic or matronymic is made from the parent's given name, a wife takes or
/// keeps her husband's family name by the convention, a grandparent may be a namesake, and no two
/// living siblings share a given name (`person_names_unique` in id order, s05 8.6). The language is
/// the site's base language (a site does not record a history-split daughter).
pub fn person_name(st: &mut WorldState, or: &WorldOracles, site: SiteId, pid: PersonId, sex: Sex) -> (Option<String>, Option<SimEvent>) {
    match name_record(st, or, site, pid, sex) {
        Ok(r) => (Some(r.display().to_string()), None),
        Err(we_names::NameError::Disabled) => (None, None),
        Err(e) => (None, st.gap(NAME_GAP, format!("{pid:?}:{e}"))),
    }
}

/// The name record behind `person_name`. A person who is not in the state has no known kin.
pub(crate) fn name_record(st: &WorldState, or: &WorldOracles, site: SiteId, pid: PersonId, sex: Sex) -> Result<std::sync::Arc<we_names::NameRecord>, we_names::NameError> {
    let lang = we_names::LanguageId::base(st.seed, st.sites.get(site).and_then(|s| s.name_lang).unwrap_or(0));
    let (mother, father) = st.people.get(pid).map_or((None, None), |p| (p.core.mother, p.core.father));
    // Siblings: the living children of the same mother (else of the same father), and this person.
    let kin_of = |o: &crate::state::PersonCore| match (mother, father) {
        (Some(m), _) => o.mother == Some(m),
        (None, Some(f)) => o.father == Some(f),
        _ => false,
    };
    let mut group: Vec<(PersonId, Sex)> = st.people.iter().filter(|(id, o)| *id != pid && o.core.alive && kin_of(&o.core)).filter_map(|(id, o)| o.core.sex.map(|s| (id, s))).collect();
    group.push((pid, sex));
    group.sort_by_key(|(id, _)| *id);
    let reqs = group.iter().map(|(id, s)| name_request(st, or, lang, *id, *s, NAME_DEPTH, true)).collect::<Result<Vec<_>, _>>()?;
    let recs = or.names.person_names_unique(st.names.languages(), &reqs)?;
    // One record per request, in the order of `group`, which holds `pid` once.
    Ok(recs[group.partition_point(|(id, _)| *id < pid)].clone())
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
        let (name, name_gap) = person_name(st, or, site, who, sex);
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
        out.extend(name_gap);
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
    use crate::tests::{oracles, site_a, world};
    use std::sync::Arc;
    use we_names::{LanguageId, NameKey, NameService, NamesSettings, PersonNameRequest};

    /// Oracles whose names service has these settings.
    fn oracles_named(settings: NamesSettings) -> WorldOracles {
        let mut or = oracles(false);
        or.names = Arc::new(NameService::new(settings).expect("names service"));
        or
    }

    /// The first birth of a couple under `or`: the child, its stored name, the name in the event and
    /// the name gaps of the day.
    fn first_birth(or: &WorldOracles) -> (PersonId, Option<String>, Option<String>, Vec<String>) {
        let (mut st, ids) = world(46, or);
        let (husband, wife) = (ids[0], ids[1]);
        for (p, sex, rel, head) in [(husband, Sex::Male, Relation::Head, None), (wife, Sex::Female, Relation::Wife, Some(husband))] {
            let x = st.people.get_mut(p).expect("person");
            x.core.sex = Some(sex);
            x.core.relation = Some(rel);
            x.core.head = head;
        }
        let s = st.sites.get(site_a()).expect("site");
        let (clock, day_min) = (s.clock(st.epoch), s.day_min);
        let p_day = BIRTHS_PER_WOMAN_YEAR * f64::from(day_min) / MINUTES_PER_YEAR as f64;
        let from = clock.local(st.now).day.0;
        let d = (from..from + 200_000).find(|d| stream(st.seed, D_VITAL).sub(wife).sub(*d).unit("birth") < p_day).expect("a birth day");
        let ev = births(&mut st, or, site_a(), LocalDay(d), clock.day_start(LocalDay(d + 1)));
        let (child, told) = ev.iter().find_map(|e| match e { SimEvent::PersonBorn { who, mother, name, .. } if *mother == wife => Some((*who, name.clone())), _ => None }).expect("a birth");
        let gaps = ev.iter().filter_map(|e| match e { SimEvent::Gap { code } if code.starts_with(NAME_GAP) => Some(code.clone()), _ => None }).collect();
        (child, st.people.get(child).expect("child").core.name.clone(), told, gaps)
    }

    #[test]
    fn a_newborn_the_names_service_cannot_name_is_a_gap() {
        // One syllable of at most two phonemes in one attempt: no root and morpheme fit.
        let (child, stored, told, gaps) = first_birth(&oracles_named(NamesSettings { max_syllables: 1, max_phonemes: 2, attempts: 1, ..NamesSettings::default() }));
        assert_eq!((stored, told), (None, None));
        assert_eq!(gaps.len(), 1, "{gaps:?}");
        assert!(gaps[0].starts_with(&format!("{NAME_GAP}:{child:?}:cannot compose a name")), "{gaps:?}");
        // With the default settings the same child has a name and no gap.
        let (same, stored, told, gaps) = first_birth(&oracles(false));
        assert_eq!(same, child);
        assert!(stored.is_some() && stored == told, "{stored:?} {told:?}");
        assert_eq!(gaps, Vec::<String>::new());
    }

    #[test]
    fn a_world_without_names_reports_no_name_gap() {
        let (_, stored, told, gaps) = first_birth(&oracles_named(NamesSettings { enabled: false, ..NamesSettings::default() }));
        assert_eq!((stored, told, gaps), (None, None, Vec::new()));
    }

    /// A father or a husband who cannot be named fails the name that needs him: the patronymic or
    /// the married surname is not left out silently.
    #[test]
    fn a_relative_who_cannot_be_named_is_reported() {
        for by_marriage in [false, true] {
            let (mut st, ids) = world(46, &oracles(false));
            let (man, woman) = (ids[0], if by_marriage { ids[1] } else { ids[2] });
            st.people.get_mut(man).expect("man").core.sex = Some(Sex::Male);
            let w = &mut st.people.get_mut(woman).expect("woman").core;
            w.sex = Some(Sex::Female);
            if by_marriage {
                w.relation = Some(Relation::Wife);
                w.head = Some(man);
            } else {
                w.father = Some(man);
            }
            // Limits and a language in which her own words compose and his do not.
            let (or, k, want) = (4..=12u8)
                .find_map(|max_phonemes| {
                    let or = oracles_named(NamesSettings { max_phonemes, attempts: 1, ..NamesSettings::default() });
                    let (k, e) = (0..200u32).find_map(|k| {
                        let lang = LanguageId::base(st.seed, k);
                        let mut hers = PersonNameRequest::new(lang, NameKey::person(woman), we_names::Sex::F);
                        if !by_marriage {
                            hers.father_line = Some(NameKey::Family(man.0));
                        }
                        or.names.person_name(st.names.languages(), &hers).ok()?;
                        let his = PersonNameRequest::new(lang, NameKey::person(man), we_names::Sex::M);
                        or.names.person_name(st.names.languages(), &his).err().map(|e| (k, e))
                    })?;
                    Some((or, k, e))
                })
                .expect("such limits and language");
            st.sites.get_mut(site_a()).expect("site").name_lang = Some(k);
            assert_eq!(name_record(&st, &or, site_a(), woman, Sex::Female).err(), Some(want.clone()));
            let (name, gap) = person_name(&mut st, &or, site_a(), woman, Sex::Female);
            assert_eq!(name, None);
            let text = format!("{NAME_GAP}:{woman:?}:{want}");
            assert!(matches!(&gap, Some(SimEvent::Gap { code }) if *code == text), "{gap:?}");
        }
    }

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
