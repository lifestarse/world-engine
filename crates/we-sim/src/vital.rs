//! Vital events of daily life \[NEW\]: conception, birth, nursing, coming of age, marriage, birthdays and the day's
//! weather at a site. They run at every local midnight in every tier, also in folds; every draw is keyed by (person,
//! local day), so the outcome does not depend on how an advance is split or on who watches.
use crate::daily::HOME_FACTS_FROM_Y;
use crate::det::{stream, D_VITAL};
use crate::estate::{feel, teach};
use crate::events::SimEvent;
use crate::household::{same_dwelling, same_household, shares_purse};
use crate::kin::{children_of, kin_kind, pair_bases};
use crate::larder::holder;
use crate::law::in_custody;
use crate::life::{birth_rate, kin_age, kind_or_human, work_age_y, Family, KinAge, PersonKind};
use crate::oracles::WorldOracles;
use crate::state::{
    ControlKind, Maternity, Means, Origin, Person, PersonInit, Relation, WorldState,
};
use std::collections::BTreeSet;
use we_body::book::Meal;
use we_contracts::effect::WoundSpec;
use we_contracts::error::ContractError;
use we_contracts::genesis::TechTier;
use we_contracts::keys::{FactId, SpeciesId};
use we_contracts::scales::{Sex, WoundKind};
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::math;
use we_core::scale::BodyPart;
use we_core::sched::Lod;
use we_core::time::{Instant, LocalDay, Span, MINUTES_PER_YEAR};
use we_mind::mind::mood::Emotion;
use we_mind::person::ties::TieAxis;
use we_mind::Econ;
use we_perception::knowledge::Value;
use we_society::village::{NEVER_WED, READY_F_Y, READY_M_Y, SEEK_PER_YEAR, SEEK_TO_Y, WED_GAP_Y};

/// Fertile age range of a woman \[NEW\] \[unverified\], human years: read through `life::PersonKind`.
pub const FERTILE_FROM_Y: f64 = 16.0;
pub const FERTILE_TO_Y: f64 = 45.0;
/// Days a child is carried, and days after a birth in which its mother does not conceive \[unverified\]: standard days of a
/// human, longer or shorter by `PersonKind::pace`.
pub const GESTATION_DAYS: i64 = 280;
pub const NURSING_DAYS: i64 = 330;
/// Labour begins this share of the gestation before the birth \[unverified\]: 8 h of 280 days.
const LABOUR_SHARE: f64 = 1.0 / 840.0;
/// Share of her blood a mother loses at a birth \[unverified\]: up to 0.5 l is normal (WHO), of the 4.2 l of a woman.
const BIRTH_BLOOD_SHARE: f64 = 0.12;
/// First milk of a newborn, in days of its rest \[unverified\]: what holds it over until its first day is settled.
const FIRST_MILK_DAYS: f64 = 1.0 / 3.0;
/// Days between two looks for a partner.
const SEEK_DAYS: i64 = 30;
/// Whole standard years lived at `at` (0 before birth).
pub fn whole_years(born: Instant, at: Instant) -> i64 {
    at.since(born).as_minutes_floor().max(0) / MINUTES_PER_YEAR
}

/// The partner of a woman inside her household: the head when she is the head's partner, or
/// the head's partner when she is the head. Alive and living at the same site.
pub fn partner_of(st: &WorldState, pid: PersonId) -> Option<PersonId> {
    let p = st.people.get(pid)?;
    if p.on_road() {
        return None;
    }
    let ok = |x: PersonId| {
        st.people
            .get(x)
            .is_some_and(|o| o.core.alive && o.is_at(p.core.site))
    };
    match (p.core.relation, p.core.head) {
        (Some(r), Some(h)) if r.is_partner() && h != pid => ok(h).then_some(h),
        _ => st
            .people
            .iter()
            .find(|(id, o)| {
                *id != pid
                    && o.core.alive
                    && o.is_at(p.core.site)
                    && o.core.head == Some(pid)
                    && o.core.relation.is_some_and(Relation::is_partner)
            })
            .map(|(id, _)| id),
    }
}

/// \[NEW\] The partner of a person wherever the two are now: of one settlement and alive. `partner_of` asks besides that
/// they are together.
pub(crate) fn spouse_of(st: &WorldState, pid: PersonId) -> Option<PersonId> {
    let p = st.people.get(pid)?;
    let home = p.home_site();
    match (p.core.relation, p.core.head) {
        (Some(r), Some(h)) if r.is_partner() && h != pid => st
            .people
            .get(h)
            .filter(|o| o.core.alive && o.home_site() == home)
            .map(|_| h),
        _ => st
            .people
            .iter()
            .find(|(id, o)| {
                *id != pid
                    && o.core.alive
                    && o.core.head == Some(pid)
                    && o.core.relation.is_some_and(Relation::is_partner)
                    && o.home_site() == home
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
            // Recorded but not in the world: the root, so all his children share his name.
            Some(u) => {
                pid = u;
                break;
            }
            None => break,
        }
    }
    we_names::NameKey::Family(pid.0)
}

/// The house key of a person (s05 8.5, `SurnameRule::House`): the head at the root of the household.
/// Kin and partners of a head belong to the head's house (a partner who marries in takes the house
/// name); a head belongs to the house of the parents, the father's first, unless that parent lives
/// in the head's own household. Who followed a head who died, seen or not, belongs to that one's house. A person with
/// none of them founds a house. The dead count: a house keeps its name after its head.
fn house_of(st: &WorldState, mut pid: PersonId) -> we_names::NameKey {
    let head_of = |p: PersonId| {
        let c = &st.people.get(p)?.core;
        c.head
            .filter(|h| *h != p && st.people.contains(*h) && crate::household::of_the_house(c))
    };
    let parent_of = |p: PersonId| {
        let c = &st.people.get(p)?.core;
        [c.father, c.mother]
            .into_iter()
            .flatten()
            .find(|u| st.people.contains(*u))
            .filter(|u| head_of(*u) != Some(p))
    };
    let before = |p: PersonId| {
        st.people
            .get(p)
            .and_then(|x| x.core.succeeded)
            .filter(|u| *u != p)
    };
    for _ in 0..LINE_DEPTH {
        match head_of(pid)
            .or_else(|| before(pid))
            .or_else(|| parent_of(pid))
        {
            // The first head is the key also when nobody ever saw him.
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
    or: &WorldOracles,
    l: &we_names::Language,
    kind: we_names::NameKind,
    key: we_names::NameKey,
    sex: Option<Sex>,
) -> Result<we_names::NameDraft, we_names::NameError> {
    let mut req = we_names::NameRequest::new(l.id, kind, key);
    req.sex = sex.map(name_sex);
    Ok(or.names.word_for(&or.speech, &req, &[])?.0)
}

/// The given name of a relative, looking `depth` generations of namesakes up. Who was named keeps the name he got: the
/// variant of it is stored, and only variant 0 can come from a namesake.
fn given_name(
    st: &WorldState,
    or: &WorldOracles,
    l: &we_names::Language,
    pid: PersonId,
    sex: Sex,
    depth: u8,
) -> Result<we_names::NameDraft, we_names::NameError> {
    let (variant, stored) = st
        .people
        .get(pid)
        .and_then(|p| Some((p.core.name_variant, p.core.given.clone()?)))
        .map_or((0, None), |(v, g)| (v, Some(g)));
    // The name he bears stands, whatever the rule would give him today.
    let his = |d: &we_names::NameDraft| stored.as_ref().is_none_or(|g| *g == d.display);
    if variant == 0 {
        if let Some(d) = namesake_of(st, or, l, pid, depth)?.filter(his) {
            return Ok(d);
        }
    }
    let req = we_names::NameRequest::person(l.id, we_names::NameKey::person(pid), name_sex(sex))
        .with_variant(variant);
    let drawn = or.names.word_for(&or.speech, &req, &[])?.0;
    Ok(match &stored {
        Some(g) if !his(&drawn) => we_names::NameDraft::simple(g, g, drawn.gender),
        _ => drawn,
    })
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
    // A recorded parent who is not in the world has the sex of the role.
    let given = |parent: Option<PersonId>, role: Sex| {
        let sex = |p: PersonId| st.people.get(p).map_or(Some(role), |x| x.core.sex);
        match parent.and_then(|p| Some((p, sex(p)?))) {
            Some((p, s)) => given_name(st, or, l, p, s, NAME_DEPTH - 1).map(Some),
            None => Ok(None),
        }
    };
    match conv.patronymic {
        we_names::ParentName::Father => r.father_given = given(core.father, Sex::Male)?,
        we_names::ParentName::Mother => r.mother_given = given(core.mother, Sex::Female)?,
        we_names::ParentName::None => {}
    }
    r.namesakes.extend(namesake_of(st, or, l, pid, NAME_DEPTH)?);
    if let Some(sp) = spouse_of(st, pid).filter(|_| wed) {
        r.married = true;
        if conv.marriage != we_names::MarriageRule::Keep {
            if let Some(key) = family_key(st, conv.surname, sp) {
                r.spouse_family = Some(word(or, l, we_names::NameKind::Family, key, None)?);
            }
        }
    }
    Ok(r)
}

/// Gap code of a person the names service could not name.
pub const NAME_GAP: &str = "sim.names.person";

/// \[NEW\] Names a person in the language of a site and stores the name, the given name and its variant; Some = the gap to
/// log. In a world without names (`NameError::Disabled`) nothing happens; every other error leaves the person as he was,
/// together with a `NAME_GAP` that holds the person id and the error (None when the same gap was reported before).
/// Kin-aware (s05 B3, 8.5): the surname follows the line of the real parents or the house, a patronymic or matronymic
/// is made from the parent's given name, the marriage rule of the convention decides about the spouse's family name, a
/// grandparent may be a namesake, and no two living siblings share a given name (s05 8.6). The language is the site's
/// base language (a site does not record a history-split daughter).
pub fn name_person(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    pid: PersonId,
    sex: Sex,
) -> Option<SimEvent> {
    match name_record(st, or, site, pid, sex) {
        Ok((variant, rec)) => {
            if let Some(p) = st.people.get_mut(pid) {
                p.core.name = Some(rec.display().to_string());
                p.core.given = Some(rec.given().to_string());
                p.core.name_variant = variant;
            }
            None
        }
        Err(we_names::NameError::Disabled) => None,
        Err(e) => st.gap(NAME_GAP, format!("{pid:?}:{e}")),
    }
}

/// The language of the names of a site.
fn site_language(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
) -> Result<std::sync::Arc<we_names::Language>, we_names::NameError> {
    if !or.names.settings().enabled {
        return Err(we_names::NameError::Disabled);
    }
    let base = st.sites.get(site).and_then(|s| s.name_lang).unwrap_or(0);
    or.names
        .language_in(&or.speech, or.speech.numbered(st.lang_seed, base))
}

/// \[NEW\] The given names of the living brothers and sisters (children of the same mother, else of the same father),
/// lower case, whatever their ids: the stored ones. A sibling without a name holds none.
fn taken_given(st: &WorldState, pid: PersonId) -> BTreeSet<String> {
    let Some(me) = st.people.get(pid).map(|p| &p.core) else {
        return BTreeSet::new();
    };
    let sibling = |o: &crate::state::PersonCore| match (me.mother, me.father) {
        (Some(m), _) => o.mother == Some(m),
        (None, Some(f)) => o.father == Some(f),
        _ => false,
    };
    st.people
        .iter()
        .filter(|(id, o)| *id != pid && o.core.alive && sibling(&o.core))
        .filter_map(|(_, o)| Some(o.core.given.as_ref()?.to_lowercase()))
        .collect()
}

/// The variant and the name record behind `name_person`. A person who is not in the state has no known kin.
pub(crate) fn name_record(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    pid: PersonId,
    sex: Sex,
) -> Result<(u16, std::sync::Arc<we_names::NameRecord>), we_names::NameError> {
    let lang = site_language(st, or, site)?;
    or.names.person_name_apart(
        &or.speech,
        &name_request(st, or, &lang, pid, sex, true)?,
        &taken_given(st, pid),
    )
}

/// The name after a wedding: the given name stays, the rest follows the marriage rule. When the new name would bring
/// another given name the old one stays, with a gap. Who has no given name of the service keeps what he has.
fn rename(st: &mut WorldState, or: &WorldOracles, pid: PersonId) -> Option<SimEvent> {
    let p = st.people.get(pid)?;
    let (site, sex, variant, given) = (
        p.home_site(),
        p.core.sex?,
        p.core.name_variant,
        p.core.given.clone()?,
    );
    let named = site_language(st, or, site).and_then(|lang| {
        let mut req = name_request(st, or, &lang, pid, sex, true)?;
        req.variant = variant;
        or.names.person_name(&or.speech, &req)
    });
    match named {
        Ok(rec) if rec.given() == given => {
            st.people.get_mut(pid)?.core.name = Some(rec.display().to_string());
            None
        }
        Ok(rec) => st.gap(
            NAME_GAP,
            format!("{pid:?}:the wedding turns {given} into {}", rec.given()),
        ),
        Err(we_names::NameError::Disabled) => None,
        Err(e) => st.gap(NAME_GAP, format!("{pid:?}:{e}")),
    }
}

/// \[NEW\] Births a year of a partnered fertile woman of the species. Where everybody bears, each of a couple bears half.
fn births_per_year(tech: TechTier, kind: &PersonKind) -> f64 {
    birth_rate(tech) / kind.pace() / if kind.one_sex { 2.0 } else { 1.0 }
}

/// \[NEW\] Chance of a partnered fertile woman to conceive in a local day of `day_min` minutes. Between two births lie the
/// gestation and the nursing, in which nobody conceives; the rest of the interval 1 / `life::birth_rate` is waiting. Where
/// everybody bears, both of a couple are asked and each bears half. None = the species lives too short for this gestation.
pub fn conception_chance(tech: TechTier, kind: &PersonKind, day_min: u32) -> Option<f64> {
    let year = MINUTES_PER_YEAR as f64;
    let f = births_per_year(tech, kind);
    let wait = 1.0 / f - (GESTATION_DAYS + NURSING_DAYS) as f64 * kind.pace() * 1440.0 / year;
    (wait > 0.0).then(|| 1.0 - math::exp(-f64::from(day_min) / year / wait))
}

/// Standard days of a human as a span of the species.
fn days_of(kind: &PersonKind, days: i64) -> Span {
    Span::minutes((days as f64 * 1440.0 * kind.pace()).round() as i64)
}

/// \[NEW\] The vital day of a site: the local day `day`, which ended at `at`, of everybody present.
pub fn vital_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let ids = st.residents(site);
    vital_day_of(st, or, site, day, at, &ids)
}

/// `vital_day` of the given people. A day that was lived already (`SiteState::vital_done`) gives nothing, so no tier lives
/// it twice.
pub(crate) fn vital_day_of(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    ids: &[PersonId],
) -> Vec<SimEvent> {
    let Some(done) = st.sites.get(site).map(|s| s.vital_done) else {
        return Vec::new();
    };
    if at <= done {
        return Vec::new();
    }
    let lives = |p: &Person| p.core.alive && p.core.born <= at && at < p.core.dies;
    let ids: Vec<PersonId> = ids
        .iter()
        .copied()
        .filter(|p| st.people.get(*p).is_some_and(lives))
        .collect();
    if st.sites.get(site).is_some_and(|s| s.named0.is_none()) {
        let named = named_living(st, site, at);
        if let Some(s) = st.sites.get_mut(site) {
            s.named0 = Some(named);
        }
    }
    let mut out = birthdays_of(st, site, at, &ids);
    out.extend(come_of_age(st, or, site, at, &ids));
    // The clock went through the births of the day already where it did not leap over it.
    out.extend(
        births_until(st, or, site, at, &ids)
            .into_iter()
            .map(|(_, e)| e),
    );
    end_nursing(st, at, &ids);
    if day.0.rem_euclid(SEEK_DAYS) == 0 {
        out.extend(marriages(st, or, site, day, at, &ids));
    }
    // Last: a birth and a conception of one woman never share a midnight.
    out.extend(conceptions(st, or, site, day, at, &ids));
    if let Some(s) = st.sites.get_mut(site) {
        s.vital_done = at;
    }
    out
}

/// The named people who belong to a site and live at `at`, wherever they are.
pub(crate) fn named_living(st: &WorldState, site: SiteId, at: Instant) -> u32 {
    let n = st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.home_site() == site)
        .filter(|(_, p)| p.core.born <= at && at < p.core.dies)
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Whether `who` can be with somebody at home: no soldier, no prisoner, in no scene.
fn at_home(st: &WorldState, who: PersonId) -> bool {
    st.people
        .get(who)
        .is_some_and(|p| p.ext.squad.is_none() && p.scene_held.is_none())
        && !in_custody(st, who)
}

/// The two can have a child together: by their sexes, of one species, he in his fertile years, and both at home.
fn can_conceive(
    st: &WorldState,
    kind: &PersonKind,
    mother: PersonId,
    father: PersonId,
    at: Instant,
) -> bool {
    let (Some(m), Some(f)) = (st.people.get(mother), st.people.get(father)) else {
        return false;
    };
    let sexes = matches!((m.core.sex, f.core.sex), (Some(a), Some(b)) if kind.can_beget(a, b));
    let (from, to) = crate::origin::FERTILE_FATHER;
    let age = f.core.age_years(at);
    sexes
        && m.core.species == f.core.species
        && age >= kind.years(from)
        && age <= kind.years(to)
        && at_home(st, mother)
        && at_home(st, father)
}

/// The tests of a woman who may conceive, before anything is asked of a man.
fn fertile(p: &Person, kind: &PersonKind, at: Instant) -> bool {
    p.core.sex == Some(Sex::Female)
        && p.core.alive
        && p.body.is_some()
        && p.scene_held.is_none()
        && p.ext.maternity.is_none()
        && (kind.years(FERTILE_FROM_Y)..kind.years(FERTILE_TO_Y)).contains(&p.core.age_years(at))
}

/// The conceptions of a local day: one draw per fertile woman, keyed by (woman, day).
fn conceptions(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    ids: &[PersonId],
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some((tech, day_min)) = st.sites.get(site).map(|s| (s.tech, s.day_min())) else {
        return out;
    };
    for pid in ids.iter().copied() {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        // The cheap tests first; the species is looked up after them.
        if p.core.sex != Some(Sex::Female) || p.ext.maternity.is_some() {
            continue;
        }
        let kind = kind_or_human(or, p.core.species);
        if !fertile(p, &kind, at) {
            continue;
        }
        // A body that saves what it can does not conceive.
        let spare = (p.body.as_ref()).map_or(1.0, |b| b.needs.reserves.heals());
        let Some(chance) = conception_chance(tech, &kind, day_min) else {
            out.extend(st.gap("sim.vital.birth_rate", format!("{site:?}")));
            continue;
        };
        if stream(st.seed, D_VITAL)
            .sub(pid)
            .sub(day.0)
            .unit("conceive")
            >= chance * spare
        {
            continue;
        }
        let Some(father) = partner_of(st, pid).filter(|f| can_conceive(st, &kind, pid, *f, at))
        else {
            continue;
        };
        let due = due_of(st, &kind, pid, at);
        pass_to(st, or, pid, at);
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
        p.ext.maternity = Some(Maternity::Pregnant {
            father,
            conceived: at,
            due,
        });
        let whole = days_of(&kind, GESTATION_DAYS).as_minutes_floor() as f64;
        if let Some(b) = p.body.as_mut() {
            b.conceives(whole, 0.0, &or.body);
        }
        out.push(SimEvent::Conceived {
            who: pid,
            father,
            site,
            due,
        });
    }
    out
}

/// \[NEW\] When a child conceived at the midnight `conceived` comes: after the gestation of the species, at a minute of
/// the day drawn for it.
fn due_of(st: &WorldState, kind: &PersonKind, mother: PersonId, conceived: Instant) -> Instant {
    let u = stream(st.seed, D_VITAL)
        .sub(mother)
        .sub(conceived.minute().0)
        .unit("due");
    conceived
        .saturating_add(days_of(kind, GESTATION_DAYS))
        .saturating_add(Span::minutes((u * 1440.0) as i64))
}

/// \[NEW\] The state in which somebody created as an adult begins: a partnered woman may nurse her youngest child or carry
/// one already. Without it no settlement has a birth in its first nine months. By the pace of her species.
pub fn start_maternity(st: &mut WorldState, or: &WorldOracles, pid: PersonId, at: Instant) {
    let Some(p) = st.people.get(pid) else {
        return;
    };
    let kind = kind_or_human(or, p.core.species);
    if !fertile(p, &kind, at) {
        return;
    }
    let Some(tech) = st.sites.get(p.core.site).map(|s| s.tech) else {
        return;
    };
    let Some(father) = partner_of(st, pid).filter(|f| can_conceive(st, &kind, pid, *f, at)) else {
        return;
    };
    let head = p
        .core
        .head
        .filter(|_| p.core.relation.is_some_and(Relation::is_partner))
        .unwrap_or(pid);
    let hers = |c: &crate::state::PersonCore| match c.mother {
        Some(m) => m == pid,
        // A child without a recorded mother is one of the household.
        None => {
            c.head == Some(head) && matches!(c.relation, Some(Relation::Son | Relation::Daughter))
        }
    };
    let youngest = st
        .people
        .iter()
        .filter(|(_, c)| c.core.alive && hers(&c.core))
        .max_by_key(|(id, c)| (c.core.born, *id))
        .map(|(id, c)| (id, c.core.born));
    let nursing = youngest
        .map(|(child, born)| (child, born.saturating_add(days_of(&kind, NURSING_DAYS))))
        .filter(|(_, until)| *until > at);
    let state = if let Some((child, until)) = nursing {
        Some((Maternity::Nursing { child, until }, 0.0))
    } else {
        // The share of the time between two births that is a gestation.
        let f = births_per_year(tech, &kind);
        let u = stream(st.seed, D_VITAL).sub(pid).unit("start");
        let carried = days_of(&kind, GESTATION_DAYS).as_minutes_floor() as f64;
        (u < f * carried / MINUTES_PER_YEAR as f64).then(|| {
            let conceived =
                at.saturating_add(Span::minutes(-((u / f * MINUTES_PER_YEAR as f64) as i64)));
            let due = due_of(st, &kind, pid, conceived);
            let gone = at.since(conceived).as_minutes_floor() as f64;
            (
                Maternity::Pregnant {
                    father,
                    conceived,
                    due,
                },
                gone,
            )
        })
    };
    if let (Some((m, gone)), Some(p)) = (state, st.people.get_mut(pid)) {
        if let Some(b) = p.body.as_mut() {
            if matches!(m, Maternity::Nursing { .. }) {
                b.nurses(&or.body);
            } else {
                let whole = days_of(&kind, GESTATION_DAYS).as_minutes_floor() as f64;
                b.conceives(whole, gone, &or.body);
            }
        }
        p.ext.maternity = Some(m);
    }
}

/// Ends the nursing whose time is over. A mother whose child died eats for herself, and the interval holds.
fn end_nursing(st: &mut WorldState, at: Instant, ids: &[PersonId]) {
    for pid in ids {
        let Some((child, until)) = st
            .people
            .get(*pid)
            .filter(|p| p.scene_held.is_none())
            .and_then(|p| match p.ext.maternity {
                Some(Maternity::Nursing { child, until }) => Some((child, until)),
                _ => None,
            })
        else {
            continue;
        };
        let over = until <= at;
        if !over && st.people.get(child).is_some_and(|c| c.core.alive) {
            continue;
        }
        let Some(p) = st.people.get_mut(*pid) else {
            continue;
        };
        if over {
            p.ext.maternity = None;
        }
        if let Some(b) = p.body.as_mut() {
            b.weans();
        }
    }
}

/// \[NEW\] The body of who lives no day of his own at a Statistical site stands where it was last asked for: it comes to
/// `at` before a child begins or ends in it.
fn pass_to(st: &mut WorldState, or: &WorldOracles, who: PersonId, at: Instant) {
    let rests = st.people.get(who).is_some_and(|p| {
        (st.sites.get(p.core.site)).is_some_and(|s| s.lod == Lod::Statistical)
            && p.scene_held.is_none()
            && !crate::daily::lives_day(p, or)
    });
    if rests {
        crate::daily::rest_person(st, who, at);
    }
}

/// \[NEW\] The mother whose milk a child drinks: she nurses it, lives and is with it, and no scene has her body.
pub(crate) fn nurse_of(st: &WorldState, child: PersonId) -> Option<PersonId> {
    let c = st.people.get(child)?;
    let mother = c.core.mother?;
    let m = st.people.get(mother)?;
    let hers = matches!(m.ext.maternity, Some(Maternity::Nursing { child: x, .. }) if x == child);
    (hers
        && m.core.alive
        && m.scene_held.is_none()
        && m.is_at(c.core.site)
        && m.on_road() == c.on_road())
    .then_some(mother)
}

/// \[NEW\] The milk a child gets of the so many kcal it wants: what its mother has in her breast.
pub(crate) fn suckle(st: &mut WorldState, child: PersonId, kcal: f64) -> Meal {
    nurse_of(st, child)
        .and_then(|m| st.people.get_mut(m)?.body.as_mut())
        .map_or_else(Meal::default, |b| b.needs.reserves.give_milk(kcal))
}

/// \[NEW\] `suckle` over minutes nobody looked at: the milk, kcal, and what its mother ate for it.
pub(crate) fn suckled(st: &mut WorldState, child: PersonId, kcal: f64, minutes: f64) -> (f64, f64) {
    nurse_of(st, child)
        .and_then(|m| st.people.get_mut(m)?.body.as_mut())
        .map_or((0.0, 0.0), |b| {
            let (milk, ate) = b.needs.reserves.milk_passed(kcal, minutes);
            (milk.kcal, ate)
        })
}

/// \[NEW\] When her labour begins, or in labour when her child comes; None = neither is before her. In a scene she bears
/// after it. Nothing of it happens before the minute her body has lived to.
fn next_step(p: &Person, or: &WorldOracles) -> Option<Instant> {
    let t = match p.ext.maternity {
        Some(Maternity::Pregnant { due, .. }) => {
            let whole = days_of(&kind_or_human(or, p.core.species), GESTATION_DAYS);
            let before = whole.as_minutes_floor() as f64 * LABOUR_SHARE;
            due.saturating_add(Span::minutes(-(before.round() as i64)))
        }
        Some(Maternity::Labour { due, .. }) if p.scene_held.is_none() => due,
        _ => return None,
    };
    let t = t.max(p.cursor);
    (p.core.alive && t < p.core.dies).then_some(t)
}

/// \[NEW\] The first minute after `after` at which a labour begins or a child comes at a site the clock goes through
/// (`advance_timed`). A Statistical site has its births at its midnights.
pub(crate) fn next_birth_step(
    st: &WorldState,
    or: &WorldOracles,
    after: Instant,
) -> Option<Instant> {
    st.people
        .values()
        .filter(|p| p.ext.maternity.is_some())
        .filter(|p| {
            st.sites
                .get(p.core.site)
                .is_some_and(|s| s.lod != Lod::Statistical)
        })
        .filter_map(|p| next_step(p, or))
        .filter(|t| *t > after)
        .min()
}

/// \[NEW\] The labours that began and the births among `ids`, people of `site`, up to `at`, each at its own minute. What
/// was lived already is not lived again. The child joins the household of its mother at age 0.
pub(crate) fn births_until(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    ids: &[PersonId],
) -> Vec<(Instant, SimEvent)> {
    let next = |st: &WorldState, m: PersonId| {
        let t = next_step(st.people.get(m)?, or).filter(|t| *t <= at)?;
        Some((t, m))
    };
    let mut steps: BTreeSet<(Instant, PersonId)> =
        ids.iter().filter_map(|m| next(st, *m)).collect();
    let mut out = Vec::new();
    while let Some((t, mother)) = steps.pop_first() {
        let state = st.people.get(mother).and_then(|p| p.ext.maternity.clone());
        let rows = match state {
            Some(Maternity::Pregnant { father, due, .. }) => {
                labour(st, or, site, mother, father, due, t)
            }
            Some(Maternity::Labour { father, due }) => {
                birth(st, or, site, mother, father, due, t, at)
            }
            _ => Vec::new(),
        };
        out.extend(rows.into_iter().map(|e| (t, e)));
        steps.extend(next(st, mother));
    }
    out
}

/// `births_until` of everybody at the site, without the instants.
#[cfg(test)]
pub(crate) fn births(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<SimEvent> {
    let ids = st.residents(site);
    births_until(st, or, site, at, &ids)
        .into_iter()
        .map(|(_, e)| e)
        .collect()
}

/// \[NEW\] Her labour begins at `t`: the pain wakes her, she leaves what she does and cries for help. In a scene the scene
/// goes on; at a Statistical site nobody lives the hour.
fn labour(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    mother: PersonId,
    father: PersonId,
    due: Instant,
    t: Instant,
) -> Vec<SimEvent> {
    let Some(p) = st.people.get_mut(mother) else {
        return Vec::new();
    };
    p.ext.maternity = Some(Maternity::Labour { father, due });
    let free = p.scene_held.is_none();
    let mut out = vec![SimEvent::Labour {
        who: mother,
        site,
        due,
        at: t,
    }];
    let lived = st
        .sites
        .get(site)
        .is_some_and(|s| s.lod != Lod::Statistical);
    if !(free && lived) {
        return out;
    }
    if crate::care::rouse(st, or, mother, t, &mut out) && t >= st.now {
        if let Some(p) = st.people.get_mut(mother) {
            let old = p.plan.busy_until;
            p.plan.busy_until = old.min(t.minute().0);
            st.schedule_wake(mother, Some(old));
        }
        out.extend(crate::care::cry_for_help(st, or, mother, t).1);
    }
    out
}

/// Whose household a child of `mother` joins, as what of its head, and whether that has to be written down (`lives_in`).
fn joins(st: &WorldState, mother: PersonId, sex: Sex) -> (PersonId, Relation, bool) {
    let by_sex = |f: Relation, m: Relation| if sex == Sex::Female { f } else { m };
    let own = by_sex(Relation::Daughter, Relation::Son);
    let Some(m) = st.people.get(mother) else {
        return (mother, own, false);
    };
    let head = m
        .core
        .head
        .filter(|h| *h != mother && st.people.get(*h).is_some_and(|x| x.core.alive));
    match (m.core.relation, head) {
        (Some(r), Some(h)) if r.is_partner() => (h, own, false),
        (Some(Relation::Daughter), Some(h)) => (
            h,
            by_sex(Relation::Granddaughter, Relation::Grandson),
            false,
        ),
        (Some(Relation::Sister | Relation::Granddaughter), Some(h)) => (h, Relation::Cousin, true),
        _ => (mother, own, false),
    }
}

/// \[NEW\] The child of `mother`, due at `due`, comes at `t`. `until`: where the bodies of a Statistical site stand.
#[allow(clippy::too_many_arguments)]
fn birth(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    mother: PersonId,
    father: PersonId,
    due: Instant,
    t: Instant,
    until: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let lived = st
        .sites
        .get(site)
        .is_some_and(|s| s.lod != Lod::Statistical);
    if lived {
        out.extend(crate::daily::catch_up_person(st, or, mother, t));
    } else {
        pass_to(st, or, mother, t);
    }
    // She may have died of her wounds on the way to it.
    let Some(m) = st.people.get(mother).filter(|m| m.core.alive) else {
        return out;
    };
    let kind = kind_or_human(or, m.core.species);
    let drawn = if stream(st.seed, D_VITAL)
        .sub(mother)
        .sub(due.minute().0)
        .unit("sex")
        < 0.5
    {
        Sex::Female
    } else {
        Sex::Male
    };
    let sex = kind.body_sex(drawn);
    let (head, relation, lives_in) = joins(st, mother, sex);
    let (address, home, species, in_town) =
        (m.ext.address, m.ext.home, m.core.species, m.core.in_town);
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
    let mut init = PersonInit::new(format!("born.{}.{}", mother.0, due.minute().0), site);
    init.relation = Some(relation);
    init.head = Some(head);
    init.age = Some(0.0);
    init.sex = Some(sex);
    init.species = species;
    init.mother = Some(mother);
    init.father = Some(father);
    init.in_town = Some(in_town);
    init.means = Means::Newborn;
    init.lives_in = lives_in;
    let who = match st.add_person_at(or, init, t) {
        Ok((who, ev)) => {
            out.extend(
                ev.into_iter()
                    .filter(|e| !matches!(e, SimEvent::Materialised { .. })),
            );
            who
        }
        Err(e) => {
            out.extend(st.gap("sim.vital.birth", format!("{mother:?}:{e}")));
            // It would be refused again.
            if let Some(p) = st.people.get_mut(mother) {
                p.ext.maternity = None;
                if let Some(b) = p.body.as_mut() {
                    b.weans();
                }
            }
            return out;
        }
    };
    // The kin graph is recorded by add_person_at, so the name sees the real parents.
    let name_gap = name_person(st, or, site, who, sex);
    let place = crate::agents::where_at(st, mother, t);
    let mut name = None;
    if let Some(c) = st.people.get_mut(who) {
        name = c.core.name.clone();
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
            .place(ActorId::Person(who), pl, None, Some(t))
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
        name: name.clone(),
        at: t,
    });
    out.extend(name_gap);
    let from = if lived { t } else { until };
    out.extend(delivery(st, or, &kind, mother, father, who, name, t, from));
    out
}

/// \[NEW\] "person.<id>.born", its value the name of the child, or "born" when it has none.
pub fn birth_fact(child: PersonId) -> Result<FactId, ContractError> {
    FactId::new(format!("person.{child}.born"))
}

/// What a birth does to the body of the mother, to the minds of both parents and to what their home knows. The wound makes
/// it real in every tier: she is unwell, so she lives the next days in her body also in a fold. `from`: where
/// her body stands.
#[allow(clippy::too_many_arguments)]
fn delivery(
    st: &mut WorldState,
    or: &WorldOracles,
    kind: &PersonKind,
    mother: PersonId,
    father: PersonId,
    child: PersonId,
    name: Option<String>,
    at: Instant,
    from: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    // Her matter: the child is what she built, and she makes its first milk.
    let hungry = (st.people.get(child).and_then(|c| c.body.as_ref()))
        .map_or(0.0, |b| b.needs.reserves.bmr() * FIRST_MILK_DAYS);
    let born = (st.people.get_mut(mother).and_then(|p| p.body.as_mut())).and_then(|b| {
        let born = b.bears(&or.body)?;
        Some((born, b.needs.reserves.first_milk(hungry)))
    });
    if let (Some((born, milk)), Some(b)) =
        (born, st.people.get_mut(child).and_then(|c| c.body.as_mut()))
    {
        b.born_of(born);
        b.eat_meal(milk);
    }
    if let Some(p) = st.people.get_mut(mother) {
        p.ext.maternity = Some(Maternity::Nursing {
            child,
            until: at.saturating_add(days_of(kind, NURSING_DAYS)),
        });
        if let Some(b) = p.body.as_mut() {
            b.bleeds_out(BIRTH_BLOOD_SHARE * b.blood_volume_l());
            let wound = WoundSpec {
                id: None,
                part: Some(BodyPart::Abdomen),
                kind: WoundKind::Cut,
                severity: 1,
                bleed_ml_min: 0.0,
                dirty_water: false,
            };
            crate::daily::wound_body(b, &wound);
        }
        // The days before the birth are not lived with the wound.
        p.cursor = p.cursor.max(from);
    }
    let Some(site) = st.people.get(mother).map(|p| p.core.site) else {
        return out;
    };
    let there = |p: PersonId| {
        st.people
            .get(p)
            .is_some_and(|x| x.core.alive && x.is_at(site) && x.ext.squad.is_none())
            && !in_custody(st, p)
    };
    let near = there(father);
    let family: Vec<PersonId> = st
        .residents(site)
        .into_iter()
        .filter(|p| *p != mother && *p != child && *p != father)
        .filter(|p| {
            st.people.get(*p).is_some_and(|x| {
                kind_or_human(or, x.core.species).human_years(x.core.age_years(at))
                    > HOME_FACTS_FROM_Y
            })
        })
        .filter(|p| same_dwelling(st, *p, mother) || same_household(st, *p, mother))
        .collect();
    for pid in [Some(mother), Some(father).filter(|_| near)]
        .into_iter()
        .flatten()
    {
        out.extend(feel(
            st,
            or,
            pid,
            "birth",
            child,
            Emotion::Joy,
            10,
            at,
            "sim.vital.news",
        ));
    }
    let fact = match birth_fact(child) {
        Ok(f) => f,
        Err(e) => {
            out.extend(st.gap("sim.vital.news", e));
            return out;
        }
    };
    let value = Value::text(name.unwrap_or_else(|| "born".to_string()));
    out.extend(teach(
        st,
        mother,
        fact.clone(),
        value.clone(),
        None,
        at,
        "sim.vital.news",
    ));
    for pid in Some(father).filter(|_| near).into_iter().chain(family) {
        out.extend(teach(
            st,
            pid,
            fact.clone(),
            value.clone(),
            Some(mother),
            at,
            "sim.vital.news",
        ));
    }
    out
}

/// The economy a person of this trade starts with, drawn as at his creation; a refusal is a gap.
fn drawn_econ(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    occupation: Option<&str>,
    mate: Option<PersonId>,
    at: Instant,
) -> (Option<Econ>, Option<SimEvent>) {
    match crate::work::econ_of_trade(st, or, pid, occupation, mate, at) {
        None => (None, None),
        Some(Ok(e)) => (Some(e), None),
        Some(Err(e)) => (None, st.gap("sim.econ.start", format!("{pid:?}:{e}"))),
    }
}

/// Who came of working age in the day takes up a trade: his own if he has one, else that of his household where trades are
/// inherited, else one the settlement works in. He gets the job and its income; cash, goods and a lease would come from
/// nowhere.
fn come_of_age(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    ids: &[PersonId],
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some((len, tech)) = st.sites.get(site).map(|s| (s.local_day.len, s.tech)) else {
        return out;
    };
    let start = at.saturating_add(-len);
    let work = work_age_y(tech);
    for pid in ids.iter().copied() {
        let Some(p) = st
            .people
            .get(pid)
            .filter(|p| p.econ.job.as_ref().is_none_or(|j| !j.employed()))
        else {
            continue;
        };
        // Nobody of an age far from it needs a look at his species.
        let age = p.core.age_years(at);
        let w = kind_or_human(or, p.core.species).years(work);
        if !(p.core.age_years(start) < w && w <= age) {
            continue;
        }
        let of = |x: Option<PersonId>| x.and_then(|x| st.people.get(x)?.core.occupation.clone());
        let inherited = || {
            of(p.core.head)
                .or_else(|| of(p.core.father))
                .or_else(|| of(p.core.mother))
        };
        let trade = p
            .core
            .occupation
            .clone()
            .or_else(|| {
                if tech < TechTier::Industrial {
                    inherited()
                } else {
                    None
                }
            })
            .or_else(|| crate::lacks::lacking_trade(st, or, pid, ids, site, at));
        match &trade {
            Some(t) => {
                // He works where the others of his trade do.
                let mate = crate::work::mate_of(st, ids, t);
                let (econ, gap) = drawn_econ(st, or, pid, Some(t.as_str()), mate, at);
                out.extend(gap);
                if let (Some(e), Some(p)) = (econ, st.people.get_mut(pid)) {
                    // What the hirer of a dead parent still owes him comes along when he works for the same one.
                    let old = p.econ.job.take();
                    p.econ.job = e.job;
                    if let (Some(old), Some(new)) = (old, p.econ.job.as_mut()) {
                        if old.hirer == new.hirer {
                            new.owed_s += old.owed_s;
                        }
                    }
                    p.econ.income = e.income;
                    p.core.occupation = trade.clone();
                }
            }
            None => out.extend(st.gap("sim.vital.trade", format!("{pid:?}"))),
        }
        let occupation = st.people.get(pid).and_then(|p| p.core.occupation.clone());
        out.push(SimEvent::CameOfAge {
            who: pid,
            site,
            occupation,
        });
    }
    out
}

/// Somebody free and ready to marry.
struct Single {
    id: PersonId,
    kind: PersonKind,
    species: Option<SpeciesId>,
    sex: Sex,
    /// Human years.
    age: f64,
}

/// The two could marry, as far as sex, species, age, kin and houses go.
fn suits(st: &WorldState, a: &Single, b: &Single) -> bool {
    a.id != b.id
        && a.kind.can_beget(a.sex, b.sex)
        && a.species == b.species
        && (a.age - b.age).abs() <= WED_GAP_Y
        && !close_kin(st, a.id, b.id)
        && movable(st, a.id, b.id).is_some()
}

/// Somebody of the townspeople nobody has named yet becomes the partner of `who`. He was counted in the population
/// already, so the settlement does not grow by him. None: the townspeople are all named, or there are as many
/// named living as there were at first (a limit of what is followed, not of nature).
fn wed_from_town(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    who: &Single,
) -> Option<Vec<SimEvent>> {
    let named = named_living(st, site, at);
    let s = st.sites.get(site)?;
    if u64::from(named) >= s.population || s.named0.is_none_or(|n| named >= n) {
        return None;
    }
    let (age, in_town) = st
        .people
        .get(who.id)
        .map(|p| (p.core.age_years(at), p.core.in_town))?;
    let (sex, relation) = if who.sex == Sex::Female {
        (Sex::Male, Relation::Husband)
    } else {
        (Sex::Female, Relation::Wife)
    };
    let sex = who.kind.body_sex(sex);
    let natural = format!("town.{site}.{}.{}", who.id, day.0);
    let family = Family {
        head_age: age,
        head_sex: who.sex,
        mother_age: None,
        partner: None,
    };
    let KinAge::At(age) = kin_age(&who.kind, st.seed, &natural, relation, &family) else {
        return None;
    };
    let mut init = PersonInit::new(natural, site);
    init.age = Some(age);
    init.sex = Some(sex);
    init.species = who.species;
    init.in_town = Some(in_town);
    init.means = Means::Drawn;
    let (new, mut out) = match st.add_person_at(or, init, at) {
        Ok(made) => made,
        Err(e) => {
            return Some(
                st.gap("sim.vital.partner", format!("{:?}:{e}", who.id))
                    .into_iter()
                    .collect(),
            )
        }
    };
    out.extend(name_person(st, or, site, new, sex));
    out.extend(crate::homes::assign_new(st, &BTreeSet::from([new])));
    crate::customs::years_before(st, or, &BTreeSet::from([new]), at);
    let dwelling = st
        .people
        .get(new)
        .map(|p| (crate::hazards::dwelling_key(p), p.ext.address));
    let home = dwelling
        .as_ref()
        .map(|(key, _)| crate::hazards::home_place_id(st.seed, site, key));
    if let Some(p) = st.people.get_mut(new) {
        p.ext.home = home;
    }
    match wed(st, or, who.id, new, at) {
        Ok(rows) => out.extend(rows),
        Err(why) => out.extend(st.gap("sim.vital.partner", format!("{:?}:{why}", who.id))),
    }
    // Who moved in with the other lives in a house that is known already.
    let own = st.people.get(new).and_then(|p| p.ext.home);
    if let Some((label, address)) = dwelling.filter(|_| own == home) {
        crate::hazards::register_home(st, new, None, home, |_| true, label, address);
    }
    if let Some(place) = own {
        if let Err(e) = st
            .whereabouts
            .place(ActorId::Person(new), place, None, Some(at))
        {
            out.extend(st.gap("sim.vital.place", format!("{new:?}:{e}")));
        }
    }
    Some(out)
}

/// The weddings of a day on which people look for a partner: every free, ready woman in id order draws, and takes the free,
/// ready man she is closest to. Who finds nobody among the named, man or woman, finds somebody among the other
/// townspeople by the same draw (`wed_from_town`), if there is one.
fn marriages(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    ids: &[PersonId],
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(day_min) = st.sites.get(site).map(|s| s.day_min()) else {
        return out;
    };
    let mut wedded: BTreeSet<PersonId> = BTreeSet::new();
    for (id, p) in st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.core.relation.is_some_and(Relation::is_partner))
    {
        if let Some(h) = p
            .core
            .head
            .filter(|h| st.people.get(*h).is_some_and(|x| x.core.alive))
        {
            wedded.extend([id, h]);
        }
    }
    let singles: Vec<Single> = ids
        .iter()
        .copied()
        .filter(|id| !wedded.contains(id) && at_home(st, *id))
        .filter_map(|id| {
            let p = st.people.get(id)?;
            // Whoever is driven from outside marries only by his own act, a visitor at home.
            if p.control != ControlKind::Npc || p.home_site() != site {
                return None;
            }
            let (kind, sex) = (kind_or_human(or, p.core.species), p.core.sex?);
            let age = kind.human_years(p.core.age_years(at));
            let draw = stream(st.seed, D_VITAL).sub(id);
            let (from, width) = if sex == Sex::Female {
                READY_F_Y
            } else {
                READY_M_Y
            };
            let ready = draw.unit("never") >= NEVER_WED && age >= from + width * draw.unit("ready");
            ready.then_some(Single {
                id,
                kind,
                species: p.core.species,
                sex,
                age,
            })
        })
        .collect();
    let chance = 1.0
        - math::exp(
            -SEEK_PER_YEAR * SEEK_DAYS as f64 * f64::from(day_min) / MINUTES_PER_YEAR as f64,
        );
    let m = at.minute().0;
    let seeks = |seed, who: &Single| {
        who.age < SEEK_TO_Y && stream(seed, D_VITAL).sub(who.id).sub(day.0).unit("seek") < chance
    };
    for her in singles.iter().filter(|x| x.sex == Sex::Female) {
        if wedded.contains(&her.id) || !seeks(st.seed, her) {
            continue;
        }
        let his = |him: &&Single| !wedded.contains(&him.id) && suits(st, her, him);
        let close = |him: &Single| {
            let bases = pair_bases(st, her.id, him.id);
            let of = |a, b| {
                i32::from(
                    st.ties
                        .value(a, b, TieAxis::Close, m, &bases, day_min, &or.mind.ties),
                )
            };
            of(her.id, him.id) + of(him.id, her.id)
        };
        let best = singles
            .iter()
            .filter(his)
            .map(|him| {
                (
                    std::cmp::Reverse(close(him)),
                    (him.age - her.age - 3.0).abs(),
                    him.id,
                )
            })
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let Some((_, _, him)) = best else {
            if let Some(rows) = wed_from_town(st, or, site, day, at, her) {
                out.extend(rows);
                wedded.insert(her.id);
            }
            continue;
        };
        // Both were asked everything `wed` refuses for.
        if let Ok(rows) = wed(st, or, her.id, him, at) {
            out.extend(rows);
            wedded.extend([her.id, him]);
        }
    }
    for him in singles.iter().filter(|x| x.sex != Sex::Female) {
        if wedded.contains(&him.id) || !seeks(st.seed, him) {
            continue;
        }
        // A named woman who would have him may still draw on another day.
        let waits = singles.iter().any(|her| {
            her.sex == Sex::Female
                && her.age < SEEK_TO_Y
                && !wedded.contains(&her.id)
                && suits(st, her, him)
        });
        if waits {
            continue;
        }
        if let Some(rows) = wed_from_town(st, or, site, day, at, him) {
            out.extend(rows);
            wedded.insert(him.id);
        }
    }
    out
}

/// Whether two people are too near of kin to marry: a common parent or grandparent, one of them that of the other, or,
/// where no parents are recorded, two kin of one household.
fn close_kin(st: &WorldState, a: PersonId, b: PersonId) -> bool {
    let up = |p: PersonId| {
        st.people
            .get(p)
            .map_or([None, None], |x| [x.core.mother, x.core.father])
            .into_iter()
            .flatten()
    };
    let near = |p: PersonId| {
        let mut out = BTreeSet::from([p]);
        for u in up(p) {
            out.insert(u);
            out.extend(up(u));
        }
        out
    };
    if !near(a).is_disjoint(&near(b)) {
        return true;
    }
    let (Some(pa), Some(pb)) = (st.people.get(a), st.people.get(b)) else {
        return false;
    };
    let head = |id: PersonId, p: &Person| p.core.head.unwrap_or(id);
    let kin = |p: &Person| {
        p.core
            .relation
            .is_some_and(|r| r == Relation::Head || kin_kind(r).is_some())
    };
    head(a, pa) == head(b, pb) && kin(pa) && kin(pb)
}

/// The head in whose household somebody lives as its kin; None = he lives by himself or heads his own.
fn lives_with(p: &Person, pid: PersonId) -> Option<PersonId> {
    let kin = p.core.lives_in || p.core.relation.is_some_and(shares_purse);
    p.core
        .head
        .filter(|h| *h != pid && kin && p.core.relation != Some(Relation::Head))
}

/// Whether somebody lives as a child in the house of another.
fn lives_with_kin(st: &WorldState, who: PersonId) -> bool {
    st.people.get(who).is_some_and(|p| {
        lives_with(p, who).is_some()
            && matches!(p.core.relation, Some(Relation::Son | Relation::Daughter))
    })
}

/// The living people of the household `head` heads.
fn band(st: &WorldState, head: PersonId) -> Vec<PersonId> {
    st.people
        .iter()
        .filter(|(id, p)| p.core.alive && lives_with(p, *id) == Some(head))
        .map(|(id, _)| id)
        .collect()
}

/// Who moves to whom in a wedding: (host, guest, whether they found a new house). None = two households that cannot
/// become one.
fn movable(st: &WorldState, a: PersonId, b: PersonId) -> Option<(PersonId, PersonId, bool)> {
    let (pa, pb) = (st.people.get(a)?, st.people.get(b)?);
    // Two who leave the houses of their parents found one with him whose house holds more ground; of equals with the elder.
    let ground = |p: &Person, id| lives_with(p, id).map_or(0.0, |h| crate::holdings::held(st, h));
    match (lives_with(pa, a).is_none(), lives_with(pb, b).is_none()) {
        (false, false) => {
            let more = ground(pb, b).total_cmp(&ground(pa, a));
            let a_hosts = more.then((pa.core.born, a).cmp(&(pb.core.born, b))).is_le();
            Some(if a_hosts { (a, b, true) } else { (b, a, true) })
        }
        (true, false) => Some((a, b, false)),
        (false, true) => Some((b, a, false)),
        (true, true) => {
            let (of_a, of_b) = (band(st, a), band(st, b));
            // Only children come along.
            let follows = |band: &[PersonId]| {
                band.iter().all(|p| {
                    st.people.get(*p).is_some_and(|x| {
                        matches!(x.core.relation, Some(Relation::Son | Relation::Daughter))
                    })
                })
            };
            let a_hosts = (of_a.len(), std::cmp::Reverse(a)) > (of_b.len(), std::cmp::Reverse(b));
            let order = if a_hosts {
                [(a, b, of_b.as_slice()), (b, a, of_a.as_slice())]
            } else {
                [(b, a, of_a.as_slice()), (a, b, of_b.as_slice())]
            };
            let host = order
                .into_iter()
                .find(|(_, _, band)| follows(band))
                .map(|(host, guest, _)| (host, guest, false));
            host
        }
    }
}

/// \[NEW\] Marries two people: one household, one roof, the ties and the names of a couple. Err = why not: "self", "dead",
/// "site" (not of one settlement, or not both there), "wedded", "house" (no household can take in the other).
pub fn wed(
    st: &mut WorldState,
    or: &WorldOracles,
    a: PersonId,
    b: PersonId,
    at: Instant,
) -> Result<Vec<SimEvent>, &'static str> {
    if a == b {
        return Err("self");
    }
    let (Some(pa), Some(pb)) = (
        st.people.get(a).filter(|p| p.core.alive),
        st.people.get(b).filter(|p| p.core.alive),
    ) else {
        return Err("dead");
    };
    let site = pa.core.site;
    if !pa.is_at(site) || !pb.is_at(site) || pa.home_site() != site || pb.home_site() != site {
        return Err("site");
    }
    if spouse_of(st, a).is_some() || spouse_of(st, b).is_some() {
        return Err("wedded");
    }
    let (host, guest, new_house) = movable(st, a, b).ok_or("house")?;
    let mut out = Vec::new();
    // Who leaves the house of his parents takes his part of what it holds, or is paid for where hands are scarce.
    let houses = (holder(st, guest), holder(st, host));
    let paid = lives_with_kin(st, guest)
        && crate::customs::hands_paid(st, or, houses, guest, at, &mut out);
    for who in [
        Some(guest).filter(|_| !paid),
        Some(host).filter(|_| new_house),
    ]
    .into_iter()
    .flatten()
    {
        let c = st.people.get(who).map(|p| (p.core.relation, p.core.head));
        if let Some((Some(Relation::Son | Relation::Daughter), Some(parent))) = c {
            let waiting = children_of(st, parent)
                .into_iter()
                .filter(|c| {
                    st.people
                        .get(*c)
                        .is_some_and(|p| p.core.head == Some(parent))
                })
                .count();
            crate::holdings::portion(st, parent, who, waiting);
        }
    }
    let mut movers = if new_house {
        Vec::new()
    } else {
        band(st, guest)
    };
    for pid in &movers {
        if let Some(p) = st.people.get_mut(*pid) {
            p.core.head = Some(host);
        }
    }
    if let Some(p) = st.people.get_mut(guest) {
        let word = match p.core.sex {
            Some(Sex::Female) => Relation::Wife,
            Some(Sex::Male) => Relation::Husband,
            None => Relation::Spouse,
        };
        p.core.relation = Some(kind_or_human(or, p.core.species).relation(word));
        p.core.head = Some(host);
        p.core.lives_in = false;
    }
    movers.push(guest);
    if new_house {
        let trade = st.people.get(host).and_then(|p| p.core.occupation.clone());
        if st.people.get(host).is_some_and(|p| p.econ.home.is_none()) {
            let (econ, gap) = drawn_econ(st, or, host, trade.as_deref(), None, at);
            out.extend(gap);
            if let (Some(e), Some(p)) = (econ, st.people.get_mut(host)) {
                p.econ.home = e.home;
            }
        }
        if let Some(p) = st.people.get_mut(host) {
            p.core.relation = Some(Relation::Head);
            p.core.head = None;
            p.core.lives_in = false;
        }
        out.extend(crate::homes::assign_new(st, &BTreeSet::from([host, guest])));
    } else {
        let of_host = st.people.get(host).map(|p| {
            (
                p.ext.address,
                p.ext.home,
                p.ext.displaced.clone(),
                p.core.in_town,
            )
        });
        if let Some((address, home, displaced, in_town)) = of_host {
            for pid in &movers {
                if let Some(p) = st.people.get_mut(*pid) {
                    p.ext.address = address;
                    p.ext.home = home;
                    p.ext.displaced = displaced.clone();
                    p.core.in_town = in_town;
                }
            }
        }
    }
    // One household, one lease, one larder: that of its head. Cash and goods stay with their owners, and the purse is
    // pooled (`household::purse_head`).
    let mut brought = Vec::new();
    for pid in &movers {
        if let Some(p) = st.people.get_mut(*pid) {
            p.econ.home = None;
            brought.extend(p.econ.larder.drain());
        }
    }
    if let Some(p) = st.people.get_mut(host) {
        for lot in brought {
            p.econ.larder.put(lot);
        }
    }
    raise_ties(st, or, site, host, guest, at);
    for pid in [host, guest] {
        out.extend(rename(st, or, pid));
    }
    let all = st.residents(site);
    crate::customs::held(st, crate::customs::WEDDING, &all, at);
    out.push(SimEvent::Wed {
        a,
        b,
        head: host,
        site,
    });
    Ok(out)
}

/// Both sides of a couple are at least as close and trusting as a couple starts; nothing is lowered.
fn raise_ties(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    a: PersonId,
    b: PersonId,
    at: Instant,
) {
    let day_min = st.sites.get(site).map_or(or.bare.day_min, |s| s.day_min());
    let (close, trust) = Relation::Wife.tie_start();
    let (m, bases) = (at.minute().0, pair_bases(st, a, b));
    for (x, y) in [(a, b), (b, a)] {
        for (axis, want) in [(TieAxis::Close, close), (TieAxis::Trust, trust)] {
            // One shift is bounded (`TieConfig::max_step`).
            loop {
                let missing = i32::from(want)
                    - i32::from(st.ties.value(x, y, axis, m, &bases, day_min, &or.mind.ties));
                if missing <= 0
                    || st
                        .ties
                        .shift_scale(x, y, axis, missing, m, &bases, day_min, &or.mind.ties)
                        <= 0
                {
                    break;
                }
            }
        }
    }
}

/// Birthdays that fell into the local day of a site ending at `at`.
pub fn birthdays(st: &WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    birthdays_of(st, site, at, &st.residents(site))
}

fn birthdays_of(st: &WorldState, site: SiteId, at: Instant, ids: &[PersonId]) -> Vec<SimEvent> {
    let Some(len) = st.sites.get(site).map(|s| s.local_day.len) else {
        return Vec::new();
    };
    let start = at.saturating_add(-len);
    let mut out = Vec::new();
    for pid in ids.iter().copied() {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        // Who arrived within the day has told the hours before on the road.
        let from = p.ext.trail.last().map_or(start, |(_, t)| start.max(*t));
        let (a, b) = (whole_years(p.core.born, from), whole_years(p.core.born, at));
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

/// The weather of the local day that ended at `at`, from its hours, those the hazards of the day read too; an oracle
/// without hours gives four samples a quarter of a day apart.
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
    let (lat, lon, len) = (s.lat, s.lon, s.local_day.len);
    let start = at.saturating_add(-len);
    let hours = crate::oracles::hours_between(wx.as_ref(), lat, lon, start, at);
    let mut rows: Vec<crate::oracles::WeatherSample> = hours
        .iter()
        .flat_map(|h| &h.rows)
        .filter_map(crate::weather::sample_of_row)
        .collect();
    if rows.is_empty() {
        rows.extend((0..4i64).filter_map(|k| {
            wx.at(
                lat,
                lon,
                start.saturating_add(Span::ms(len.as_ms() * k / 4)),
            )
        }));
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
