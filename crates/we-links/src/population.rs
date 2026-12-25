//! Human population parameters and parents of a person (w2 3.11 link_creatures, "Human population
//! params (heredity by country, nutrition by food_months, climate) and parents").
//!
//! The body of a person is `we_body::profile::make_profile` with
//! * the population of the person's country (`population_params(seed, key, food_months, t_mean_c)`):
//!   the key is the country (`country:<id>`), else the settlement (`settlement:<id>`), else the
//!   whole world (`world`): heredity of mean height and sexual dimorphism by country;
//! * the food stock of the country (else of the settlement) in months: stunting and BMI by
//!   nutrition; none recorded = the species means without a nutrition correction;
//! * the yearly mean temperature of the place: Bergmann's BMI slope;
//! * the parents: always [mother, father]; the stored origin's parents when the person has one,
//!   else the household rule (a head, or anybody the household points to as its head: the
//!   household's mother and father; a son or daughter: the
//!   head and the head's husband or partner, ordered by the head's sex; a brother or sister: the
//!   head's mother and father), every missing place a virtual world ancestor `anc:<key>:m|f`
//!   (`we_sim::origin::parents_of`). Virtual ancestors have deterministic person ids
//!   (`we_sim::det::person_id`), so their heights are fixed draws of the world too.

use crate::registry::LinkWorldData;
use crate::scene::SceneActor;
use we_body::profile::{make_profile, population_params, BodyProfile, Occupation, PopulationParams};
use we_contracts::scales::FearState;
use we_core::gap::Gap;
use we_core::id::PersonId;
use we_core::time::Instant;
use we_sim::{Person, Relation, WorldOracles, WorldState};

/// Heredity key of a person's population (w2 3.11): the country, else the settlement, else the
/// world.
pub fn population_key(st: &WorldState, pid: PersonId) -> String {
    let Some(p) = st.people.get(pid) else { return "world".to_string() };
    match st.sites.get(p.core.site) {
        Some(s) => match s.polity {
            Some(c) => format!("country:{}", c.0),
            None => format!("settlement:{}", p.core.site),
        },
        None => "world".to_string(),
    }
}

/// Food stock of the person's country in months, else of the settlement (w2 3.11 `state_rec` then
/// `settlement_rec`); None when neither is recorded.
pub fn food_months_of(st: &WorldState, data: &LinkWorldData, pid: PersonId) -> Option<f64> {
    let p = st.people.get(pid)?;
    let site = st.sites.get(p.core.site);
    site.and_then(|s| s.polity).and_then(|c| data.food_months.get(&c).copied()).or_else(|| data.site_food_months.get(&p.core.site).copied()).filter(|f| f.is_finite())
}

/// Population parameters of a person (w2 3.11 population_of): country heredity, nutrition from
/// the food stock, climate from the place's yearly mean temperature (None = no Bergmann shift).
pub fn population_of(st: &WorldState, data: &LinkWorldData, pid: PersonId, t_mean_c: Option<f64>) -> PopulationParams {
    population_params(st.seed, &population_key(st, pid), food_months_of(st, data, pid), t_mean_c.filter(|t| t.is_finite()))
}

/// Natural key of a household member of `head` with one of the relations (lowest id first).
fn member(st: &WorldState, head: Option<PersonId>, rel: &[Relation]) -> Option<String> {
    st.people.iter().find(|(_, x)| x.core.head == head && head.is_some() && x.core.relation.is_some_and(|k| rel.contains(&k))).map(|(_, x)| x.core.natural.clone())
}

/// [mother, father] natural keys of a person (w2 3.11 parents_of; see the module doc). None for
/// an unknown person.
pub fn parents_of(st: &WorldState, pid: PersonId) -> Option<[String; 2]> {
    let p = st.people.get(pid)?;
    if let Some(o) = &p.core.origin {
        return Some(o.parents.clone());
    }
    let mut out = we_sim::origin::parents_of(&p.core.natural);
    let (m, f) = match p.core.relation {
        // a head (by relation, or as the person others in the household point to)
        Some(Relation::Head) | None => (member(st, Some(pid), &[Relation::Mother]), member(st, Some(pid), &[Relation::Father])),
        Some(Relation::Son | Relation::Daughter) => match p.core.head.and_then(|h| st.people.get(h)) {
            Some(h) => {
                let partner = member(st, p.core.head, &[Relation::Husband, Relation::Wife, Relation::Spouse, Relation::Partner]);
                // the head is the mother unless known to be male (Python: no body -> 'f')
                if h.core.sex == Some(we_contracts::scales::Sex::Male) {
                    (partner, Some(h.core.natural.clone()))
                } else {
                    (Some(h.core.natural.clone()), partner)
                }
            }
            None => (None, None),
        },
        Some(Relation::Brother | Relation::Sister) => (member(st, p.core.head, &[Relation::Mother]), member(st, p.core.head, &[Relation::Father])),
        _ => (None, None),
    };
    if let Some(m) = m {
        out[0] = m;
    }
    if let Some(f) = f {
        out[1] = f;
    }
    Some(out)
}

/// Person ids of the parents (real persons or virtual ancestors, both deterministic).
pub fn parent_ids(st: &WorldState, pid: PersonId) -> Option<[PersonId; 2]> {
    let [m, f] = parents_of(st, pid)?;
    Some([we_sim::det::person_id(st.seed, &m), we_sim::det::person_id(st.seed, &f)])
}

/// Occupation of a person for the body rules: the we-sim occupation key read as a we-body
/// occupation (snake_case name), None when it is not one of them.
pub fn body_occupation(st: &WorldState, pid: PersonId) -> Option<Occupation> {
    let key = st.people.get(pid)?.core.occupation.clone()?;
    serde_json::from_value(serde_json::Value::String(key)).ok()
}

/// Arguments of `make_profile` from the world (w2 3.11 profile_args): population and parents.
pub fn profile_args(st: &WorldState, data: &LinkWorldData, pid: PersonId, t_mean_c: Option<f64>) -> Option<(PopulationParams, [PersonId; 2])> {
    Some((population_of(st, data, pid, t_mean_c), parent_ids(st, pid)?))
}

/// The body profile of a person built from the world (age at the world's now, sex, occupation,
/// population and parents). None for an unknown person or a refused profile.
pub fn profile_of(st: &WorldState, data: &LinkWorldData, params: &we_body::params::BodyParams, pid: PersonId, t_mean_c: Option<f64>, near_water: bool) -> Option<BodyProfile> {
    let p = st.people.get(pid)?;
    let (pop, parents) = profile_args(st, data, pid, t_mean_c)?;
    let age = p.core.age_years(st.now);
    make_profile(st.seed, pid, age, p.core.sex, body_occupation(st, pid), near_water, &pop, &parents, params).ok()
}

/// Puts a body profile on a scene actor: age, sex, height, mass and the hearing threshold shift
/// (`SceneActor.hearing_loss_db`, used by speech and the chase). Non-finite figures are skipped.
pub fn apply_profile(a: &mut SceneActor, prof: &BodyProfile) {
    if prof.age.is_finite() {
        a.sheet.age_years = prof.age;
    }
    if prof.sex.is_some() {
        a.sheet.sex = prof.sex;
    }
    if prof.cm.is_finite() && prof.cm > 0.0 {
        a.sheet.height_m = prof.cm / 100.0;
    }
    if prof.kg.is_finite() && prof.kg > 0.0 {
        a.sheet.mass_kg = prof.kg;
    }
    if prof.hearing_db.is_finite() && prof.hearing_db >= 0.0 {
        a.hearing_loss_db = prof.hearing_db;
    }
}

/// \[NEW\] (spec-mind-perc:F4) The fear state a person is in at `at` from its stored fear
/// (`mind.fear`, 0..100, halving every 10 minutes): the heaviest state whose arousal bound
/// (`arousal_fear_level`, 0.7 / 0.9 = 70 / 90) the fear reaches. The hazard writers store at least
/// the bound of panic for who panics, so that minute reads back as Panic.
pub fn felt_fear(p: &Person, or: &WorldOracles, at: Instant) -> FearState {
    let fear = p.mind.fear.at(at.minute().0, &or.mind.morale);
    let level = &or.body.cfg.arousal_fear_level;
    FearState::ALL.iter().rev().copied().find(|f| level.get(f).is_some_and(|x| fear >= 100.0 * x)).unwrap_or(FearState::Steady)
}

/// A scene actor of a world person (we-world request 4, w3 3.2): standing at 'pos', with the
/// stored body profile (age, sex, height, mass, hearing), the body's posture, sleep, pain, needs,
/// life, consciousness, blood loss and wounds, the occupation, the mind's skill sheet, the
/// languages and the fear state of the stored fear ([`felt_fear`]). The body is read at the world's
/// now, the fear at `first`, the actor's first moment: a scene never lowers a fear state, so a fear
/// that calms before a scene that starts later is not brought in. Scene placement (facing, side,
/// group), gear and ties are the host's (they come from the scene spec and the item and tie books).
/// None for an unknown person. A refused skill sheet (a job tenure that is no number of years, a
/// learned skill outside the built-in sheet) seats the actor without skills and comes back as the
/// gap `links.actor.skill_sheet` (the person and the error), which the host logs: this reader
/// cannot write the world's gap log.
pub fn actor_of(st: &WorldState, or: &WorldOracles, pid: PersonId, pos: we_core::geo::Xy, first: Instant) -> Option<(SceneActor, Option<Gap>)> {
    let p = st.people.get(pid)?;
    let id = we_core::id::ActorId::Person(pid);
    let mut a = SceneActor::person(id, pos);
    if let Some(b) = p.body.as_ref() {
        apply_profile(&mut a, &b.profile);
        let ctx = st.step_ctx(pid, st.now);
        a.posture = b.posture;
        a.asleep = b.asleep();
        a.pain = if b.pain.is_finite() { (b.pain / 100.0).clamp(0.0, 1.0) } else { 0.0 };
        let nv = b.needs_view(&ctx, &or.body);
        a.needs = Some(crate::scene::NeedsSnap { hunger: (nv.hunger_pm / 1000.0).clamp(0.0, 1.0), thirst: (nv.thirst_pm / 1000.0).clamp(0.0, 1.0), sleep_debt_h: 0.0 });
        a.alive = b.vit.alive;
        a.unconscious = b.vit.loc_cause.is_some();
        if b.blood.lost_l.is_finite() {
            a.sheet.blood_lost_l = b.blood.lost_l.max(0.0);
        }
        a.sheet.wounds = b.wounds.iter().map(we_contracts::body::Wound::from).collect();
    } else {
        a.alive = p.core.alive;
    }
    a.job = p.core.occupation.clone();
    let years = p.econ.job.as_ref().and_then(|j| j.years);
    let gap = match we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), years, &p.mind.learned) {
        Ok(sk) => {
            a.sheet.skills = sk.pairs().into_iter().collect();
            None
        }
        Err(e) => Some(Gap::new("links.actor.skill_sheet").about(format!("{pid:?}:{e}"))),
    };
    a.langs = p.langs.iter().map(|l| (l.lang, l.level)).collect();
    a.native = p.langs.first().map(|l| l.lang);
    a.home_lang = a.native;
    a.fear = felt_fear(p, or, first);
    Some((a, gap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{start, world};
    use we_core::geo::Xy;
    use we_core::id::{CellId, SiteId};
    use we_core::scale::SkillId;
    use we_core::time::Span;

    /// spec-mind-perc:F4: an actor built from a world person has the state of its stored fear at its
    /// first moment, while the body is that of the world's now.
    #[test]
    fn an_actor_brings_the_stored_fear_of_its_first_moment() {
        let or = WorldOracles::bare();
        let (mut st, _) = world();
        let site = SiteId { cell: CellId(0), nth: 0 };
        st.sites.insert(site, we_sim::SiteState::new(site, 45.0, 0.0, start()));
        let [scared, calm] = ["scared", "calm"].map(|k| st.add_person(&or, we_sim::PersonInit::new(k, site)).unwrap().0);
        let mind = &mut st.people.get_mut(scared).unwrap().mind;
        we_mind::effects::raise_fear(mind, scared, st.now.minute().0, 90.0, &or.mind);
        let actor = |p: PersonId, min: i64| actor_of(&st, &or, p, Xy::new(1.0, 2.0), st.now.saturating_add(Span::minutes(min))).unwrap().0;
        assert_eq!((actor(scared, 0).fear, actor(calm, 0).fear), (FearState::Panic, FearState::Steady));
        // 90 halves every 10 min: 73 after 3 min, 1.4 after an hour
        assert_eq!((actor(scared, 3).fear, actor(scared, 60).fear), (FearState::Shaken, FearState::Steady));
        assert_eq!(actor(scared, 60).needs, actor(scared, 0).needs, "the body is read at the world's now");
    }

    /// A skill sheet the mind refuses is a gap that names the person and the error, not a silent
    /// actor without skills.
    #[test]
    fn a_refused_skill_sheet_is_a_gap() {
        let or = WorldOracles::bare();
        let (mut st, _) = world();
        let site = SiteId { cell: CellId(0), nth: 0 };
        st.sites.insert(site, we_sim::SiteState::new(site, 45.0, 0.0, start()));
        let who = st.add_person(&or, we_sim::PersonInit::new("odd", site)).unwrap().0;
        let (a, gap) = actor_of(&st, &or, who, Xy::new(1.0, 2.0), st.now).unwrap();
        assert!(!a.sheet.skills.is_empty() && gap.is_none(), "{gap:?}");

        let odd = SkillId(40);
        st.people.get_mut(who).unwrap().mind.learned.insert(odd, 5);
        let (a, gap) = actor_of(&st, &or, who, Xy::new(1.0, 2.0), st.now).unwrap();
        assert!(a.sheet.skills.is_empty());
        let why = we_mind::MindError::UnknownSkill(odd);
        assert_eq!(gap, Some(Gap::new("links.actor.skill_sheet").about(format!("{who:?}:{why}"))));
    }
}
