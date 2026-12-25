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
use we_body::needs::{NeedsView, EARTH_DAY_MIN, NORM_WAKE};
use we_body::profile::{make_profile, population_params, BodyProfile, Occupation, PopulationParams};
use we_core::gap::Gap;
use we_core::id::PersonId;
use we_sim::{Relation, WorldState};

pub use we_sim::action::{hands_of, native_profile};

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

/// Puts a person's standing on a scene actor, the inputs of the status rule (w2 3.9): occupation,
/// monthly income (the unit of `SiteState::ref_income`, which gives the median) and the rank of the
/// squad he serves in. The income is the person's own (`Econ.income`: wage or dues), not that of the
/// household; zero adds no income term to the status. The rank is numbered as `social::post_of`
/// reads it (w1 3.22.4: Sergeant = Ten, Captain = Hundred; a private has no post).
pub fn apply_standing(a: &mut SceneActor, p: &we_sim::Person) {
    use we_sim::polity::Rank;
    a.job = p.core.occupation.clone();
    a.income = Some(p.econ.income.0 as f64);
    a.rank = match p.ext.squad.as_ref().map(|s| s.rank) {
        None | Some(Rank::Private) => 0,
        Some(Rank::Sergeant) => 1,
        Some(Rank::Captain) => 2,
    };
}

/// Hours of sleep debt of a body \[NEW\]: the time awake its sleep pressure stands for, over the
/// waking part of a normal day (`NORM_WAKE`, scaled to the local day like the sleep levels of s06
/// 3.2). The pressure falls while asleep, so a sleeper still has the debt not slept off yet;
/// `NeedsView::sleep_level` is 0 for every sleeper and cannot give it.
pub fn sleep_debt_h(nv: &NeedsView, day_min: f64) -> f64 {
    ((nv.awake_min - NORM_WAKE * day_min / EARTH_DAY_MIN) / 60.0).max(0.0)
}

/// Why a person cannot be put in a scene.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ActorError {
    #[error("unknown person {0:?}")]
    Unknown(PersonId),
    /// The stored job or learned skills give no skill sheet. An actor without one would roll every
    /// check with skill 0.
    #[error("skill sheet of {who:?}: {err}")]
    Skills { who: PersonId, err: we_mind::MindError },
}

/// A scene actor of a world person (we-world request 4, w3 3.2): standing at 'pos', with the
/// stored body profile (age, sex, height, mass, hearing), the body's posture, sleep, pain, needs,
/// life, consciousness, blood loss and wounds, the hands of the species (`hands_of`), the standing
/// (`apply_standing`), the mind's skill sheet and the languages. Scene placement (facing, side,
/// group), gear and ties are the host's (they come from the scene spec and the item and tie books).
/// The gap is a species the biosphere does not list (`native_profile`): the host reports it.
pub fn actor_of(st: &WorldState, or: &we_sim::WorldOracles, pid: PersonId, pos: we_core::geo::Xy, now: we_core::time::Instant) -> Result<(SceneActor, Option<Gap>), ActorError> {
    let p = st.people.get(pid).ok_or(ActorError::Unknown(pid))?;
    let id = we_core::id::ActorId::Person(pid);
    let mut a = SceneActor::person(id, pos);
    let gap = match native_profile(st, or, pid) {
        Ok(Some(sp)) => {
            a.hands = vec![None; usize::from(hands_of(sp))];
            None
        }
        Ok(None) => None,
        Err(g) => Some(g),
    };
    if let Some(b) = p.body.as_ref() {
        apply_profile(&mut a, &b.profile);
        let ctx = st.step_ctx(pid, now);
        a.posture = b.posture;
        a.asleep = b.asleep();
        a.pain = if b.pain.is_finite() { (b.pain / 100.0).clamp(0.0, 1.0) } else { 0.0 };
        let nv = b.needs_view(&ctx, &or.body);
        a.needs = Some(crate::scene::NeedsSnap { hunger: (nv.hunger_pm / 1000.0).clamp(0.0, 1.0), thirst: (nv.thirst_pm / 1000.0).clamp(0.0, 1.0), sleep_debt_h: sleep_debt_h(&nv, ctx.day_min) });
        a.alive = b.vit.alive;
        a.unconscious = b.vit.loc_cause.is_some();
        if b.blood.lost_l.is_finite() {
            a.sheet.blood_lost_l = b.blood.lost_l.max(0.0);
        }
        a.sheet.wounds = b.wounds.iter().map(we_contracts::body::Wound::from).collect();
    } else {
        a.alive = p.core.alive;
    }
    apply_standing(&mut a, p);
    let years = p.econ.job.as_ref().and_then(|j| j.years);
    let sk = we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), years, &p.mind.learned).map_err(|err| ActorError::Skills { who: pid, err })?;
    a.sheet.skills = sk.pairs().into_iter().collect();
    a.langs = p.langs.iter().map(|l| (l.lang, l.level)).collect();
    a.native = p.langs.first().map(|l| l.lang);
    a.home_lang = a.native;
    Ok((a, gap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{native_model, world};
    use we_body::needs::{s_norm, s_wake, SleepAnchor};
    use we_contracts::keys::{SpeciesId, HUMAN_SPECIES};
    use we_core::geo::Xy;
    use we_core::id::{CellId, SiteId};
    use we_core::scale::SkillId;
    use we_mind::MindError;
    use we_sim::WorldOracles;

    const POS: Xy = Xy { x: 4.0, y: 5.0 };

    /// A world with one settlement and a smith of 30.
    fn smith(or: &WorldOracles) -> (WorldState, PersonId) {
        let (mut st, _) = world();
        let site = SiteId { cell: CellId(0), nth: 0 };
        st.sites.insert(site, we_sim::state::SiteState::new(site, 45.0, 10.0, st.now));
        let init = we_sim::PersonInit { age: Some(30.0), occupation: Some("smith".into()), ..we_sim::PersonInit::new("population.smith", site) };
        let who = st.add_person(or, init).unwrap().0;
        (st, who)
    }

    #[test]
    fn a_refused_skill_sheet_is_an_error_not_an_actor_without_skills() {
        let or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        assert!(!actor_of(&st, &or, who, POS, st.now).unwrap().0.sheet.skills.is_empty());
        st.people.get_mut(who).unwrap().econ.job.as_mut().expect("a smith has a job").years = Some(-1.0);
        assert_eq!(actor_of(&st, &or, who, POS, st.now), Err(ActorError::Skills { who, err: MindError::BadYears(-1.0) }));
        let p = st.people.get_mut(who).unwrap();
        p.econ.job.as_mut().unwrap().years = None;
        let unknown = SkillId(SkillId::BUILTIN);
        p.mind.learned.insert(unknown, 40);
        assert_eq!(actor_of(&st, &or, who, POS, st.now), Err(ActorError::Skills { who, err: MindError::UnknownSkill(unknown) }));
        let nobody = PersonId(u64::MAX);
        assert_eq!(actor_of(&st, &or, nobody, POS, st.now), Err(ActorError::Unknown(nobody)));
    }

    #[test]
    fn a_sleeper_brings_the_sleep_debt_of_the_body() {
        let or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        // Just fell asleep after so many hours awake.
        let mut asleep_after = |hours: f64| {
            let b = st.people.get_mut(who).unwrap().body.as_mut().expect("a body");
            let t = b.now_min();
            b.needs.sleep = SleepAnchor { asleep: true, since: t, s0: s_wake(s_norm(), hours * 60.0), until: t + 480.0, q: None };
            let day_h = st.step_ctx(who, st.now).day_min / 60.0;
            let (a, _) = actor_of(&st, &or, who, POS, st.now).unwrap();
            assert!(a.asleep);
            (a.needs.clone().unwrap().sleep_debt_h, crate::body::sleep_level(a.needs.as_ref()), day_h)
        };
        let (debt, level, day_h) = asleep_after(33.0);
        assert_eq!(day_h, 24.0);
        assert!((debt - 17.0).abs() < 0.02, "33 h awake is 17 h over a normal day: {debt}");
        assert_eq!(level, 2, "the wake threshold rises with the debt");
        let (debt, level, _) = asleep_after(15.0);
        assert_eq!((debt, level), (0.0, 0), "a normal day leaves no debt");
    }

    #[test]
    fn the_sleep_debt_is_counted_from_the_waking_part_of_the_local_day() {
        let or = WorldOracles::bare();
        let (st, who) = smith(&or);
        let b = st.people.get(who).unwrap().body.as_ref().unwrap();
        let nv = NeedsView { awake_min: 33.0 * 60.0, ..b.needs_view(&st.step_ctx(who, st.now), &or.body) };
        assert_eq!((sleep_debt_h(&nv, 1440.0), sleep_debt_h(&nv, 2880.0)), (17.0, 1.0));
    }

    #[test]
    fn a_scene_actor_has_the_hands_of_the_species() {
        let mut or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        or.model = Some(native_model(&[(78, we_acts::catalog::GRIP_MIN), (79, 0.12)]));
        let mut built = |or: &WorldOracles, species: Option<SpeciesId>| {
            st.people.get_mut(who).unwrap().core.species = species;
            let (a, gap) = actor_of(&st, or, who, POS, st.now).unwrap();
            (a.hands, gap.map(|g| g.code.to_string()))
        };
        let two = vec![None, None];
        assert_eq!(built(&or, Some(SpeciesId(79))), (vec![], None), "a body that cannot grip has no hands");
        assert_eq!(built(&or, Some(SpeciesId(78))), (two.clone(), None));
        // The template human needs no row in the biosphere; another missing species is a gap.
        assert_eq!(built(&or, Some(HUMAN_SPECIES)), (two.clone(), None));
        assert_eq!(built(&or, None), (two.clone(), None));
        assert_eq!(built(&or, Some(SpeciesId(99))), (two.clone(), Some("world.dispatch.species".into())));
        // A bare world has no biosphere to read.
        or.model = None;
        assert_eq!(built(&or, Some(SpeciesId(79))), (two, None));
    }
}
