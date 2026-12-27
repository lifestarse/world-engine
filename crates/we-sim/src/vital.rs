//! Vital events of daily life \[NEW\] (round-1 integration): births, birthdays and the day's
//! weather at a site. All three run as daily systems at the local-day boundary; every draw is
//! keyed by (person, local day), so the outcome does not depend on how an advance is split.
//! Folded days have no births and no birthday rows (the population count grows in closed form,
//! `daily::grow_population`); their weather is reported as on any other day (`daily::folded_day`).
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
    let ok = |x: PersonId| {
        st.people
            .get(x)
            .is_some_and(|o| o.core.alive && o.core.site == p.core.site)
    };
    match (p.core.relation, p.core.head) {
        (Some(r), Some(h)) if r.is_partner() && h != pid => ok(h).then_some(h),
        _ => st
            .people
            .iter()
            .find(|(id, o)| {
                *id != pid
                    && o.core.alive
                    && o.core.site == p.core.site
                    && o.core.head == Some(pid)
                    && o.core.relation.is_some_and(Relation::is_partner)
            })
            .map(|(id, _)| id),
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
/// mothers (matriline). A person with no known parent on that side heads their own line, so a root
/// and their descendants share one name.
fn line_of(st: &WorldState, mut pid: PersonId, by_father: bool) -> we_names::NameKey {
    for _ in 0..LINE_DEPTH {
        let up = st.people.get(pid).and_then(|p| {
            if by_father {
                p.core.father
            } else {
                p.core.mother
            }
        });
        match up {
            Some(u) if st.people.contains(u) => pid = u,
            _ => break,
        }
    }
    we_names::NameKey::Family(pid.0)
}

/// The house key of a person (s05 8.5, `SurnameRule::House`): the head at the root of the household.
/// Kin and partners of a head belong to the head's house (a partner who marries in takes the house
/// name); a head belongs to the house of the parents, the father's first, unless that parent lives
/// in the head's own household. A person with neither founds a house. The dead count: a house keeps
/// its name after its head.
fn house_of(st: &WorldState, mut pid: PersonId) -> we_names::NameKey {
    let head_of = |p: PersonId| {
        let c = &st.people.get(p)?.core;
        c.head.filter(|h| {
            *h != p
                && st.people.contains(*h)
                && c.relation.is_some_and(crate::household::shares_purse)
        })
    };
    let parent_of = |p: PersonId| {
        let c = &st.people.get(p)?.core;
        [c.father, c.mother]
            .into_iter()
            .flatten()
            .find(|u| st.people.contains(*u))
            .filter(|u| head_of(*u) != Some(p))
    };
    for _ in 0..LINE_DEPTH {
        match head_of(pid).or_else(|| parent_of(pid)) {
            Some(up) => pid = up,
            None => break,
        }
    }
    we_names::NameKey::Family(pid.0)
}

/// The key of a person's own family name under a surname rule; None in a language without surnames.
fn family_key(
    st: &WorldState,
    rule: we_names::SurnameRule,
    pid: PersonId,
) -> Option<we_names::NameKey> {
    match rule {
        we_names::SurnameRule::Patrilineal => Some(line_of(st, pid, true)),
        we_names::SurnameRule::Matrilineal => Some(line_of(st, pid, false)),
        we_names::SurnameRule::House => Some(house_of(st, pid)),
        we_names::SurnameRule::None => None,
    }
}

/// One generated word of a name.
fn word(
    st: &WorldState,
    or: &WorldOracles,
    l: &we_names::Language,
    kind: we_names::NameKind,
    key: we_names::NameKey,
    sex: Option<Sex>,
) -> Result<we_names::NameDraft, we_names::NameError> {
    let mut req = we_names::NameRequest::new(l.id, kind, key);
    req.sex = sex.map(name_sex);
    Ok(or.names.word_for(st.names.languages(), &req, &[])?.0)
}

/// The given name of a relative, looking `depth` generations of namesakes up.
fn given_name(
    st: &WorldState,
    or: &WorldOracles,
    l: &we_names::Language,
    pid: PersonId,
    sex: Sex,
    depth: u8,
) -> Result<we_names::NameDraft, we_names::NameError> {
    match namesake_of(st, or, l, pid, depth)? {
        Some(d) => Ok(d),
        None => word(
            st,
            or,
            l,
            we_names::NameKind::Person,
            we_names::NameKey::person(pid),
            Some(sex),
        ),
    }
}

/// The given name of the grandparent a person is named after, if any. The grandparents are offered in
/// kin order (father's father, father's mother, mother's father, mother's mother). The draw sees
/// only how many are offered, so it runs on their indices and only the chosen one is named.
fn namesake_of(
    st: &WorldState,
    or: &WorldOracles,
    l: &we_names::Language,
    pid: PersonId,
    depth: u8,
) -> Result<Option<we_names::NameDraft>, we_names::NameError> {
    let Some(core) = st.people.get(pid).map(|p| &p.core).filter(|_| depth > 0) else {
        return Ok(None);
    };
    let grandparents: Vec<(PersonId, Sex)> = [core.father, core.mother]
        .into_iter()
        .flatten()
        .filter_map(|p| st.people.get(p))
        .flat_map(|p| [p.core.father, p.core.mother])
        .flatten()
        .filter_map(|g| Some((g, st.people.get(g)?.core.sex?)))
        .collect();
    let slots: Vec<we_names::NameDraft> = (0..grandparents.len())
        .map(|i| we_names::NameDraft::simple(&i.to_string(), "", we_names::Gender::M))
        .collect();
    let drawn =
        we_names::convention::namesake(l, &we_names::NameKey::person(pid), &l.convention, &slots);
    match drawn.and_then(|d| slots.iter().position(|s| *s == d)) {
        Some(i) => given_name(st, or, l, grandparents[i].0, grandparents[i].1, depth - 1).map(Some),
        None => Ok(None),
    }
}

/// The kin-aware request for a person (s05 B3, 8.5). Of the relatives it asks only for the words
/// that the convention of the language puts into this person's name: the line or house of the
/// surname, the given name of the parent a patronymic or matronymic names, the grandparent the
/// person is named after, and the spouse's family name where marriage changes the surname. A
/// failure of one of these words is an error, because the name without it would be a wrong name; a
/// relative's word that the name does not use is never generated. Without `wed` it is the request for
/// the name before the marriage.
fn name_request(
    st: &WorldState,
    or: &WorldOracles,
    l: &we_names::Language,
    pid: PersonId,
    sex: Sex,
    wed: bool,
) -> Result<we_names::PersonNameRequest, we_names::NameError> {
    let mut r =
        we_names::PersonNameRequest::new(l.id, we_names::NameKey::person(pid), name_sex(sex));
    let Some(core) = st.people.get(pid).map(|p| &p.core) else {
        return Ok(r);
    };
    let conv = &l.convention;
    let own = family_key(st, conv.surname, pid);
    match conv.surname {
        we_names::SurnameRule::Patrilineal => r.father_line = own,
        we_names::SurnameRule::Matrilineal => r.mother_line = own,
        we_names::SurnameRule::House => r.house = own,
        we_names::SurnameRule::None => {}
    }
    let given = |parent: Option<PersonId>| match parent
        .and_then(|p| Some((p, st.people.get(p)?.core.sex?)))
    {
        Some((p, s)) => given_name(st, or, l, p, s, NAME_DEPTH - 1).map(Some),
        None => Ok(None),
    };
    match conv.patronymic {
        we_names::ParentName::Father => r.father_given = given(core.father)?,
        we_names::ParentName::Mother => r.mother_given = given(core.mother)?,
        we_names::ParentName::None => {}
    }
    r.namesakes.extend(namesake_of(st, or, l, pid, NAME_DEPTH)?);
    if let Some(sp) = partner_of(st, pid).filter(|_| wed) {
        r.married = true;
        if conv.marriage != we_names::MarriageRule::Keep {
            if let Some(key) = family_key(st, conv.surname, sp) {
                r.spouse_family = Some(word(st, or, l, we_names::NameKind::Family, key, None)?);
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
/// real parents or the house, a patronymic or matronymic is made from the parent's given name, the
/// marriage rule of the convention decides about the spouse's family name, a grandparent may be a
/// namesake, and no two living siblings share a given name (`person_names_unique` in id order, s05
/// 8.6; a sibling who cannot be named has no given name to keep apart from). The language is the
/// site's base language (a site does not record a history-split daughter).
pub fn person_name(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    pid: PersonId,
    sex: Sex,
) -> (Option<String>, Option<SimEvent>) {
    match name_record(st, or, site, pid, sex) {
        Ok(r) => (Some(r.display().to_string()), None),
        Err(we_names::NameError::Disabled) => (None, None),
        Err(e) => (None, st.gap(NAME_GAP, format!("{pid:?}:{e}"))),
    }
}

/// The name record behind `person_name`. A person who is not in the state has no known kin.
pub(crate) fn name_record(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    pid: PersonId,
    sex: Sex,
) -> Result<std::sync::Arc<we_names::NameRecord>, we_names::NameError> {
    if !or.names.settings().enabled {
        return Err(we_names::NameError::Disabled);
    }
    let lang = or.names.language_in(
        st.names.languages(),
        we_names::LanguageId::base(
            st.seed,
            st.sites.get(site).and_then(|s| s.name_lang).unwrap_or(0),
        ),
    )?;
    let (mother, father) = st
        .people
        .get(pid)
        .map_or((None, None), |p| (p.core.mother, p.core.father));
    // Siblings: the living children of the same mother (else of the same father).
    let kin_of = |o: &crate::state::PersonCore| match (mother, father) {
        (Some(m), _) => o.mother == Some(m),
        (None, Some(f)) => o.father == Some(f),
        _ => false,
    };
    // Given names are handed out in id order (the order of `people`), so only the siblings with a
    // smaller id bear on this name.
    let before = st
        .people
        .iter()
        .filter(|(id, o)| *id < pid && o.core.alive && kin_of(&o.core))
        .filter_map(|(id, o)| o.core.sex.map(|s| (id, s)));
    let unique = |reqs: &[we_names::PersonNameRequest]| {
        or.names.person_names_unique(st.names.languages(), reqs)
    };
    let mut reqs = Vec::new();
    for (id, s) in before {
        // A sibling's error is his own: it is reported when he is named, and without a name he holds no
        // given name to avoid. Where only the married name fails, he still has the one from before.
        for wed in [true, false] {
            let Ok(r) = name_request(st, or, &lang, id, s, wed) else {
                continue;
            };
            reqs.push(r);
            if unique(&reqs).is_ok() {
                break;
            }
            reqs.pop();
        }
    }
    reqs.push(name_request(st, or, &lang, pid, sex, true)?);
    // One record per request, in the order of `reqs`, which ends with `pid`.
    Ok(unique(&reqs)?[reqs.len() - 1].clone())
}

/// Births of the local day `day` of `site` that ended at `at`: every partnered fertile woman
/// draws once per day, keyed by (mother, day). The child joins the mother's household at age 0.
pub fn births(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(day_min) = st.sites.get(site).map(|s| s.day_min) else {
        return out;
    };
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
        let Some(p) = st.people.get(pid) else {
            continue;
        };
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
        let Some(father) = partner_of(st, pid) else {
            continue;
        };
        if stream(st.seed, D_VITAL).sub(pid).sub(day.0).unit("birth") < p_day {
            due.push((pid, father));
        }
    }
    for (mother, father) in due {
        let Some(m) = st.people.get(mother) else {
            continue;
        };
        let sex = if stream(st.seed, D_VITAL).sub(mother).sub(day.0).unit("sex") < 0.5 {
            Sex::Female
        } else {
            Sex::Male
        };
        let head = match (m.core.relation, m.core.head) {
            (Some(r), Some(h)) if r.is_partner() => h,
            _ => mother,
        };
        let (address, home, species) = (m.ext.address, m.ext.home, m.core.species);
        // The home the child inherits can be the one the mother has just lost: `ext.home` names the lost
        // place until the place graph is rebuilt. The record of the loss goes with it (`action::shelter_of`).
        // `homes::plan` rehouses it after its head, so the child never decides where the family lives.
        let displaced = m
            .ext
            .displaced
            .clone()
            .filter(|d| home.is_some() && d.home == home);
        let (m_nat, f_nat) = (
            m.core.natural.clone(),
            st.people.get(father).map(|f| f.core.natural.clone()),
        );
        let (province, lang) = st
            .sites
            .get(site)
            .map(|s| (s.province, s.lang))
            .unwrap_or((None, None));
        let mut init = PersonInit::new(format!("born.{}.{}", mother.0, day.0), site);
        init.relation = Some(if sex == Sex::Female {
            Relation::Daughter
        } else {
            Relation::Son
        });
        init.head = Some(head);
        init.age = Some(0.0);
        init.sex = Some(sex);
        init.species = species;
        init.mother = Some(mother);
        init.father = Some(father);
        let who = match st.add_person_at(or, init, at) {
            Ok((who, ev)) => {
                out.extend(
                    ev.into_iter()
                        .filter(|e| !matches!(e, SimEvent::Materialised { .. })),
                );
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
            c.core.origin = Some(Origin {
                parents: [
                    m_nat,
                    f_nat.unwrap_or_else(|| format!("anc:{}:f", c.core.natural)),
                ],
                born_province: province,
                born_site: Some(site),
                native: lang.into_iter().collect(),
            });
            c.ext.address = address;
            c.ext.home = home;
            c.ext.displaced = displaced;
        }
        if let Some(pl) = place {
            // The id of a newborn is new, so a row it already has is a fault: the row stands and
            // the refusal is a gap.
            if let Err(e) = st
                .whereabouts
                .place(ActorId::Person(who), pl, None, Some(at))
            {
                out.extend(st.gap("sim.vital.place", format!("{who:?}:{e}")));
            }
        }
        out.push(SimEvent::PersonBorn {
            who,
            mother,
            father: Some(father),
            site,
            sex,
            name,
        });
        out.extend(name_gap);
    }
    out
}

/// Birthdays that fell into the local day ending at `at` (a day of `day_min` minutes).
pub fn birthdays(st: &WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    let Some(day_min) = st.sites.get(site).map(|s| s.day_min) else {
        return Vec::new();
    };
    let start = at.saturating_add(Span::minutes(-i64::from(day_min)));
    let mut out = Vec::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        let (a, b) = (
            whole_years(p.core.born, start),
            whole_years(p.core.born, at),
        );
        if b > a && p.core.born <= start {
            out.push(SimEvent::Birthday {
                who: pid,
                age: b.clamp(0, i64::from(u32::MAX)) as u32,
            });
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
pub fn weather_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let Some(s) = st.sites.get(site) else {
        return Vec::new();
    };
    let Some(wx) = or.weather.as_ref() else {
        return Vec::new();
    };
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
    let t_max = rows
        .iter()
        .map(|w| w.air_c)
        .fold(f64::NEG_INFINITY, f64::max);
    let wind = rows.iter().map(|w| w.wind_m_s).fold(0.0, f64::max);
    // The parts of the wettest sample; the earliest of equally wet ones.
    let (rain, snow) = rows
        .iter()
        .map(crate::sky::rain_and_snow)
        .fold((0.0, 0.0), |a, b| if b.0 + b.1 > a.0 + a.1 { b } else { a });
    let cloud = rows.iter().map(|w| w.cloud).sum::<f64>() / n;
    let sky = sky_class(wind, rain, snow, cloud).to_string();
    let was = s.weather_last.clone();
    if was.as_deref() == Some(sky.as_str()) {
        return Vec::new();
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.weather_last = Some(sky.clone());
    }
    vec![SimEvent::Weather {
        site,
        day,
        sky,
        was,
        air_c: (round1(t_min), round1(t_max)),
        wind_m_s: round1(wind),
        precip_mm_h: round1(rain + snow),
    }]
}

#[cfg(test)]
mod tests;
