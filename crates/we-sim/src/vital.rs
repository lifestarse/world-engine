//! Vital events of daily life \[NEW\] (round-1 integration): births, birthdays and the day's
//! weather at a site. All three run as daily systems at the local-day boundary; every draw is
//! keyed by (person, local day), so the outcome does not depend on how an advance is split.
//! Days folded into a rollup have no vital events: the population count of a folded site grows
//! in closed form (`daily::grow_population`).
use crate::det::{stream, D_VITAL};
use crate::error::{SimError, SimResult};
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

/// A generated person name in the language of a site; an error when the names service refuses this
/// person or a living sibling (the names of a sibling group are drawn together).
/// Kin-aware (s05 B3, 8.5, through `NameService::person_name`): the surname follows the line of the
/// real parents, a patronymic or matronymic is made from the parent's given name, a wife takes or
/// keeps her husband's family name by the convention, a grandparent may be a namesake, and no two
/// living siblings share a given name (`person_names_unique` in id order, s05 8.6). The language is
/// the site's base language (a site does not record a history-split daughter).
pub fn person_name(st: &WorldState, or: &WorldOracles, site: SiteId, pid: PersonId, sex: Sex) -> SimResult<String> {
    name_record(st, or, site, pid, sex).map(|r| r.display().to_string())
}

/// The name record behind `person_name`.
pub(crate) fn name_record(st: &WorldState, or: &WorldOracles, site: SiteId, pid: PersonId, sex: Sex) -> SimResult<std::sync::Arc<we_names::NameRecord>> {
    let lang = we_names::LanguageId::base(st.seed, st.sites.get(site).and_then(|s| s.name_lang).unwrap_or(0));
    let core = &st.person(pid)?.core;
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
    let recs = or.names.person_names_unique(st.names.languages(), &reqs).map_err(|e| SimError::Lower(e.to_string()))?;
    // One record per request, in input order; the group is sorted by id and holds `pid` once.
    let i = group.partition_point(|(id, _)| *id < pid);
    recs.get(i).cloned().ok_or_else(|| SimError::Lower(format!("{} names for {} requests", recs.len(), reqs.len())))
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
        // The kin graph is recorded by add_person_at, so the name sees the real parents. A refused
        // name leaves the child nameless, and the refusal is a gap.
        let name = match person_name(st, or, site, who, sex) {
            Ok(name) => Some(name),
            Err(e) => {
                out.extend(st.gap("sim.vital.name", format!("{who:?}:{e}")));
                None
            }
        };
        let place = st.whereabouts.place_of(ActorId::Person(mother));
        if let Some(c) = st.people.get_mut(who) {
            c.core.name = name.clone();
            c.core.origin = Some(Origin { parents: [m_nat, f_nat.unwrap_or_else(|| format!("anc:{}:f", c.core.natural))], born_province: province, born_site: Some(site), native: lang.into_iter().collect() });
            c.ext.address = address;
            c.ext.home = home;
        }
        if let Some(pl) = place {
            // The id of a newborn is new, so a row it already has is a fault: the row stands and
            // the refusal is a gap.
            if let Err(e) = st.whereabouts.place(ActorId::Person(who), pl, None, None) {
                out.extend(st.gap("sim.vital.place", format!("{who:?}:{e}")));
            }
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
    use crate::tests::{oracles, site_a, world};
    use we_core::id::PlaceId;

    /// Runs a birth day of the couple of site a, the mother at place 1, and returns the state, the
    /// child and the events. With `taken` the child's id already has a row at that place.
    fn a_birth(or: &WorldOracles, taken: Option<PlaceId>) -> (WorldState, PersonId, Vec<SimEvent>) {
        let (mut st, ids) = world(46, or);
        let (father, mother) = (ids[0], ids[1]);
        for (p, sex, rel, head) in [(father, Sex::Male, Relation::Head, None), (mother, Sex::Female, Relation::Wife, Some(father))] {
            let c = &mut st.people.get_mut(p).expect("p").core;
            (c.sex, c.relation, c.head) = (Some(sex), Some(rel), head);
        }
        st.whereabouts.place(ActorId::Person(mother), PlaceId(1), None, None).expect("mother placed");
        let day_min = st.sites.get(site_a()).expect("a").day_min;
        let p_day = BIRTHS_PER_WOMAN_YEAR * f64::from(day_min) / MINUTES_PER_YEAR as f64;
        let day = (0..200_000i64).find(|d| stream(st.seed, D_VITAL).sub(mother).sub(*d).unit("birth") < p_day).expect("a birth day");
        let child = crate::det::person_id(st.seed, &format!("born.{}.{day}", mother.0));
        if let Some(pl) = taken {
            st.whereabouts.place(ActorId::Person(child), pl, None, None).expect("row of the child's id");
        }
        let at = st.now;
        let ev = births(&mut st, or, site_a(), LocalDay(day), at);
        assert!(ev.iter().any(|e| matches!(e, SimEvent::PersonBorn { who, .. } if *who == child)), "{ev:?}");
        (st, child, ev)
    }

    fn gaps(ev: &[SimEvent], code: &str, child: PersonId) -> usize {
        let prefix = format!("{code}:{child:?}:");
        ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with(&prefix))).count()
    }

    /// C6: a newborn is where its mother is; when the registry refuses the placement the refusal
    /// is a gap that names the child (it used to vanish), and the row it already had stands.
    #[test]
    fn c6_a_refused_placement_of_a_newborn_is_a_gap() {
        let (st, child, ev) = a_birth(&oracles(false), None);
        assert_eq!(st.whereabouts.place_of(ActorId::Person(child)), Some(PlaceId(1)));
        assert_eq!(gaps(&ev, "sim.vital.place", child), 0, "{ev:?}");
        let (st, child, ev) = a_birth(&oracles(false), Some(PlaceId(2)));
        assert_eq!(gaps(&ev, "sim.vital.place", child), 1, "{ev:?}");
        assert_eq!(st.whereabouts.place_of(ActorId::Person(child)), Some(PlaceId(2)));
    }

    /// A newborn the names service refuses is born nameless, and a gap names the child and the
    /// cause (the refusal used to vanish).
    #[test]
    fn a_refused_name_of_a_newborn_is_a_gap() {
        let name_of = |ev: &[SimEvent], child: PersonId| ev.iter().find_map(|e| match e { SimEvent::PersonBorn { who, name, .. } if *who == child => Some(name.clone()), _ => None }).expect("born");
        let mut or = oracles(false);
        let (st, child, ev) = a_birth(&or, None);
        assert_eq!(gaps(&ev, "sim.vital.name", child), 0, "{ev:?}");
        let name = st.people.get(child).expect("child").core.name.clone();
        assert!(name.is_some());
        assert_eq!(name_of(&ev, child), name);

        let off = we_names::NamesSettings { enabled: false, ..Default::default() };
        or.names = std::sync::Arc::new(we_names::NameService::new(off).expect("settings"));
        let (st, child, ev) = a_birth(&or, None);
        assert_eq!(st.people.get(child).expect("child").core.name, None);
        assert_eq!(name_of(&ev, child), None);
        let want = format!("sim.vital.name:{child:?}:{}", we_names::NameError::Disabled);
        assert_eq!(ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if *code == want)).count(), 1, "{ev:?}");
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
