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
use crate::scene::{Scene, SceneActor};
use we_body::needs::{EARTH_DAY_MIN, NORM_WAKE};
use we_body::profile::{make_profile, population_params, BodyProfile, Occupation, PopulationParams};
use we_contracts::scales::FearState;
use we_core::gap::Gap;
use we_core::id::{ActorId, PersonId};
use we_core::time::Instant;
use we_sim::{Person, Relation, WorldOracles, WorldState};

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

/// Why a world person cannot be read as a scene actor.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ActorError {
    #[error("unknown person {0:?}")]
    Unknown(PersonId),
    #[error("{0:?} cannot act")]
    NoBody(PersonId),
    #[error("skills of {0:?}: {1}")]
    Skills(PersonId, we_mind::MindError),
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

/// \[NEW\] Hours of sleep debt (w2 3.10 scene_start): the sleep pressure as waking time
/// (`NeedsView::awake_min`) beyond the normal waking span of 16 h, both on a 24 h day (a longer world
/// day stretches the span, as it does the sleep levels of s06 3.2). Sleep pays it off, so a sleeper
/// still owes what he has not slept off; `NeedsView::sleep_level` is no use here, it is 0 in sleep.
/// `body::sleep_level` reads it back on the s06 3.2 scale: the debt plus those 16 h against
/// 20/28/40/52/72 h.
pub fn sleep_debt_h(awake_min: f64, day_min: f64) -> f64 {
    (awake_min * EARTH_DAY_MIN / day_min - NORM_WAKE).max(0.0) / 60.0
}

/// Sleep phase of the scene's sleepers from their bodies (w2 3.10 scene_start, "asleep"):
/// `BodyScene::asleep_min`, the minutes slept when the scene started, negative for one who fell
/// asleep after it. The scene clock is added when a sound is heard, so the figure is the same whenever
/// it is read: for the cast at the open, for a newcomer, and for one who dozes off in the scene. An
/// awake person has no entry. The host has stepped the bodies to the scene's time (see `actor_of`). The
/// start of the scene is read on the clock of each body (`Person::body_min`), as its sleep is.
pub fn load_sleep(s: &mut Scene, st: &WorldState) {
    let ids: Vec<ActorId> = s.actors.keys().copied().collect();
    for a in ids {
        let Some(p) = a.person().and_then(|pid| st.people.get(pid)) else { continue };
        let (Some(b), Some(start)) = (p.body.as_ref(), p.body_min(s.start)) else { continue };
        if b.asleep() {
            s.body.asleep_min.insert(a, start - b.needs.sleep.since);
        } else {
            s.body.asleep_min.remove(&a);
        }
    }
}

/// A scene actor of a world person (we-world request 4, w3 3.2). It reads the body as it stands and
/// steps nothing, so the host first steps the body to the world's now: outside scenes a body lags at
/// its last daily tick, and its sleep and blood alcohol are those of that minute. Standing at 'pos',
/// with the stored body profile (age, sex, height, mass, hearing), the body's posture, sleep, pain,
/// needs (hunger, thirst, sleep debt), blood alcohol, life, consciousness, blood loss and wounds, the
/// occupation, the mind's skill sheet, the languages and the fear state of the stored fear
/// ([`felt_fear`]) at `first`, the actor's first moment: a scene never lowers a fear state, so a fear
/// that calms before a scene that starts later is not brought in. Scene placement (facing,
/// side, group), gear and ties are the host's (they come from the scene spec and the item and tie
/// books), and so is the call of `load_sleep` once he is in the scene. So are the walk, run and swim
/// speeds: they need the ground, the light and the posture of the scene, which a person alone does not
/// have. They are None (unknown, not the figures of the bare `SceneActor::person`) until the host reads
/// them from the body in the scene. The hands are those of the
/// species (`hands_of`), the income and rank come from `apply_standing`. A person whose skills cannot be
/// read (bad job years, an unknown learned skill) is an error: he never plays as an unskilled one. The
/// gap is a species the biosphere does not list (`native_profile`): the host reports it.
pub fn actor_of(st: &WorldState, or: &WorldOracles, pid: PersonId, pos: we_core::geo::Xy, first: Instant) -> Result<(SceneActor, Option<Gap>), ActorError> {
    let p = st.people.get(pid).ok_or(ActorError::Unknown(pid))?;
    let b = p.body.as_ref().ok_or(ActorError::NoBody(pid))?;
    let years = p.econ.job.as_ref().and_then(|j| j.years);
    let skills = we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), years, &p.mind.learned).map_err(|e| ActorError::Skills(pid, e))?;
    let mut a = SceneActor::person(ActorId::Person(pid), pos);
    a.world_body = true;
    (a.walk_ms, a.run_ms, a.swim_ms) = (None, None, None);
    let gap = match native_profile(st, or, pid) {
        Ok(Some(sp)) => {
            a.hands = vec![None; usize::from(hands_of(sp))];
            None
        }
        Ok(None) => None,
        Err(g) => Some(g),
    };
    apply_profile(&mut a, &b.profile);
    a.posture = b.posture;
    a.asleep = b.asleep();
    a.pain = we_body::pain::pain01(b.pain);
    let ctx = st.step_ctx(pid, st.now);
    let nv = b.needs_view(&ctx, &or.body);
    a.needs = Some(crate::scene::NeedsSnap { hunger: (nv.hunger_pm / 1000.0).clamp(0.0, 1.0), thirst: (nv.thirst_pm / 1000.0).clamp(0.0, 1.0), sleep_debt_h: sleep_debt_h(nv.awake_min, ctx.day_min) });
    if b.intox.bac_g_l.is_finite() {
        a.bac_g_l = b.intox.bac_g_l.max(0.0);
    }
    a.alive = b.vit.alive;
    a.unconscious = b.vit.loc_cause.is_some();
    if b.blood.lost_l.is_finite() {
        a.sheet.blood_lost_l = b.blood.lost_l.max(0.0);
    }
    // Body wounds become sheet wounds (the contract wound keeps the body's extra fields).
    a.sheet.wounds = b.wounds.iter().map(we_contracts::body::Wound::from).collect();
    a.sheet.skills = skills.pairs().into_iter().collect();
    apply_standing(&mut a, p);
    a.langs = p.langs.iter().map(|l| (l.lang, l.level)).collect();
    a.native = p.langs.first().map(|l| l.lang);
    a.home_lang = a.native;
    a.fear = felt_fear(p, or, first);
    Ok((a, gap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{native_model, scene, start, world};
    use we_body::needs::{s_norm, SleepAnchor};
    use we_body::sleep::sleep_stage;
    use we_contracts::config::SleepStage;
    use we_contracts::keys::{SpeciesId, HUMAN_SPECIES};
    use we_core::geo::Xy;
    use we_core::id::{CellId, SiteId};
    use we_core::scale::SkillId;
    use we_core::time::Span;
    use we_mind::MindError;

    const POS: Xy = Xy { x: 4.0, y: 5.0 };

    /// A world with one grown person, his body given to `set` with the body's own minute.
    fn world_of(set: impl FnOnce(&mut we_body::body::Body, f64)) -> (WorldState, we_sim::WorldOracles, PersonId) {
        let or = we_sim::WorldOracles::bare();
        let (mut st, _) = world();
        let site = SiteId { cell: CellId(0), nth: 0 };
        st.sites.insert(site, we_sim::state::SiteState::new(site, 45.0, 10.0, start(), 1440));
        let who = st.add_person(&or, we_sim::PersonInit::new("sleeper", site)).expect("a person").0;
        let b = st.people.get_mut(who).and_then(|p| p.body.as_mut()).expect("a body");
        let now = b.now_min();
        set(b, now);
        (st, or, who)
    }

    /// The scene with the person in it, as the host opens it.
    fn cast(st: &WorldState, or: &we_sim::WorldOracles, who: PersonId) -> (Scene, ActorId) {
        let mut s = scene("sleepers");
        let (a, _) = actor_of(st, or, who, Xy::new(1.0, 1.0), st.now).expect("an actor");
        let id = a.id;
        s.actors.insert(id, a);
        load_sleep(&mut s, st);
        (s, id)
    }

    fn wakes(s: &mut Scene, id: ActorId, db: f64) -> usize {
        (0..200).filter(|_| crate::body::wake_check(s, id, db, None, false)).count()
    }

    #[test]
    fn a_drunk_and_sleepless_sleeper_is_harder_to_wake() {
        // awake for 60 h, then asleep for half an hour, 1.5 g/L
        let (st, or, who) = world_of(|b, now| {
            b.needs.sleep = SleepAnchor::awake(now - 30.0 - 60.0 * 60.0, s_norm()).apply_sleep(now - 30.0, 480.0, None);
            b.intox.bac_g_l = 1.5;
        });
        let (mut s, id) = cast(&st, &or, who);
        let a = &s.actors[&id];
        assert!(a.asleep);
        assert_eq!(a.bac_g_l, 1.5);
        assert_eq!(crate::body::sleep_level(a.needs.as_ref()), 2, "{:?}", a.needs);
        assert!((s.body.asleep_min[&id] - 30.0).abs() < 1e-6);
        assert_eq!(sleep_stage(s.body.asleep_min[&id]), SleepStage::N3);

        // the same person after a normal day, just dozed off, sober
        let (st, or, who) = world_of(|b, now| {
            b.needs.sleep = SleepAnchor::awake(now - NORM_WAKE, s_norm()).apply_sleep(now, 480.0, None);
        });
        let (mut rested, rid) = cast(&st, &or, who);
        let a = &rested.actors[&rid];
        assert!(a.asleep);
        assert_eq!((a.bac_g_l, crate::body::sleep_level(a.needs.as_ref())), (0.0, 0));
        assert!(rested.body.asleep_min[&rid].abs() < 1e-6);

        // 65 dB: far above the threshold of light sleep, far below that of the drunk in deep sleep
        assert!(wakes(&mut rested, rid, 65.0) > 100);
        assert!(wakes(&mut s, id, 65.0) < 20);
    }

    #[test]
    fn sleep_debt_is_the_waking_time_beyond_a_normal_day() {
        assert_eq!(sleep_debt_h(0.0, 1440.0), 0.0);
        assert_eq!(sleep_debt_h(16.0 * 60.0, 1440.0), 0.0);
        assert_eq!(sleep_debt_h(30.0 * 60.0, 1440.0), 14.0);
        // a day twice as long has a waking span twice as long
        assert_eq!(sleep_debt_h(32.0 * 60.0, 2880.0), 0.0);
        assert_eq!(sleep_debt_h(60.0 * 60.0, 2880.0), 14.0);
    }

    /// The debt reaches the wake threshold on the owner's scale of s06 3.2 (20/28/40/52/72 h awake,
    /// level 0..5), for a sleeper too: 3 dB a level (s06 3.21).
    #[test]
    fn the_sleep_level_of_a_sleeper_has_the_thresholds_of_the_spec() {
        for (awake_h, level) in [(19.0, 0), (20.0, 1), (28.0, 2), (30.0, 2), (40.0, 3), (52.0, 4), (72.0, 5)] {
            let (st, or, who) = world_of(|b, now| {
                b.needs.sleep = SleepAnchor::awake(now - awake_h * 60.0, s_norm()).apply_sleep(now, 480.0, None);
            });
            let (s, id) = cast(&st, &or, who);
            let a = &s.actors[&id];
            assert!(a.asleep);
            assert_eq!(crate::body::sleep_level(a.needs.as_ref()), level, "{awake_h} h awake: {:?}", a.needs);
        }
        // on a day twice as long the thresholds are twice as far
        for (awake_h, level) in [(38.0, 0), (40.0, 1), (60.0, 2), (104.0, 4)] {
            let n = crate::scene::NeedsSnap { sleep_debt_h: sleep_debt_h(awake_h * 60.0, 2880.0), ..Default::default() };
            assert_eq!(crate::body::sleep_level(Some(&n)), level, "{awake_h} h awake on a 48 h day");
        }
    }

    #[test]
    fn the_sleep_phase_follows_the_body_through_the_scene() {
        let (mut st, or, who) = world_of(|_, _| {});
        let (mut s, id) = cast(&st, &or, who);
        assert!(!s.body.asleep_min.contains_key(&id), "awake: no phase");
        // he dozes off 20 min into the scene; 30 min later he has slept 30 min, not 50
        let p = st.people.get_mut(who).expect("the sleeper");
        p.cursor = p.cursor.saturating_add(Span::minutes(50));
        let b = p.body.as_mut().expect("a body");
        let from = b.now_min() + 20.0;
        b.t_s += 50.0 * 60.0;
        b.needs.sleep = b.needs.sleep.apply_sleep(from, 480.0, None);
        s.seconds = 50.0 * 60.0;
        load_sleep(&mut s, &st);
        assert!((s.body.asleep_min[&id] + s.seconds / 60.0 - 30.0).abs() < 1e-6);
        // awake again: no phase is kept for the next sleep
        let b = st.people.get_mut(who).and_then(|p| p.body.as_mut()).expect("a body");
        b.needs.sleep = b.needs.sleep.wake_at(b.now_min());
        load_sleep(&mut s, &st);
        assert!(!s.body.asleep_min.contains_key(&id));
    }

    /// A fold leaves the clock of the body behind the world's (`we_sim::daily::fold_timed`): who fell asleep an
    /// hour before the scene has slept an hour, not the days of the fold.
    #[test]
    fn the_sleep_phase_does_not_count_the_days_of_a_fold() {
        let (mut st, mut or, who) = world_of(|_, _| {});
        or.cfg.max_catchup_days = 5;
        st.people.get_mut(who).expect("the sleeper").core.dies = Instant::MAX;
        let until = st.now.saturating_add(Span::std_days(20));
        we_sim::daily::fold_timed(&mut st, &or, until);
        let p = st.people.get_mut(who).expect("the sleeper");
        let since_step = st.now.since(p.cursor).as_seconds_f64() / 60.0;
        let b = p.body.as_mut().expect("a body");
        let lag = st.now.total_ms() as f64 / 60_000.0 - b.now_min();
        assert!(lag > 10.0 * 1440.0, "the fold leaves the body {lag} min behind");
        b.needs.sleep = SleepAnchor::awake(b.now_min() - NORM_WAKE, s_norm()).apply_sleep(b.now_min() - 60.0, 480.0, None);
        assert!(b.asleep());
        let (mut s, id) = cast(&st, &or, who);
        s.start = st.now;
        load_sleep(&mut s, &st);
        let slept = s.body.asleep_min[&id];
        assert!((slept - 60.0 - since_step).abs() < 1e-3, "{slept} min asleep");
    }

    /// spec-mind-perc:F4: an actor built from a world person has the state of its stored fear at its
    /// first moment, while the body is that of the world's now.
    #[test]
    fn an_actor_brings_the_stored_fear_of_its_first_moment() {
        let or = WorldOracles::bare();
        let (mut st, _) = world();
        let site = SiteId { cell: CellId(0), nth: 0 };
        st.sites.insert(site, we_sim::SiteState::new(site, 45.0, 0.0, start(), 1440));
        let [scared, calm] = ["scared", "calm"].map(|k| st.add_person(&or, we_sim::PersonInit::new(k, site)).unwrap().0);
        let mind = &mut st.people.get_mut(scared).unwrap().mind;
        we_mind::effects::raise_fear(mind, scared, st.now.minute().0, 90.0, &or.mind);
        let actor = |p: PersonId, min: i64| actor_of(&st, &or, p, Xy::new(1.0, 2.0), st.now.saturating_add(Span::minutes(min))).unwrap().0;
        assert_eq!((actor(scared, 0).fear, actor(calm, 0).fear), (FearState::Panic, FearState::Steady));
        // 90 halves every 10 min: 73 after 3 min, 1.4 after an hour
        assert_eq!((actor(scared, 3).fear, actor(scared, 60).fear), (FearState::Shaken, FearState::Steady));
        assert_eq!(actor(scared, 60).needs, actor(scared, 0).needs, "the body is read at the world's now");
    }

    /// A world with one settlement and a smith of 30.
    fn smith(or: &WorldOracles) -> (WorldState, PersonId) {
        let (mut st, _) = world();
        let site = SiteId { cell: CellId(0), nth: 0 };
        st.sites.insert(site, we_sim::state::SiteState::new(site, 45.0, 10.0, st.now, 1440));
        let init = we_sim::PersonInit { age: Some(30.0), occupation: Some("smith".into()), ..we_sim::PersonInit::new("population.smith", site) };
        let who = st.add_person(or, init).unwrap().0;
        (st, who)
    }

    /// A skill sheet the mind refuses is an error that names the person and the reason, not a silent
    /// actor without skills.
    #[test]
    fn a_refused_skill_sheet_is_an_error_not_an_actor_without_skills() {
        let or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        assert!(!actor_of(&st, &or, who, POS, st.now).unwrap().0.sheet.skills.is_empty());
        st.people.get_mut(who).unwrap().econ.job.as_mut().expect("a smith has a job").years = Some(-1.0);
        assert_eq!(actor_of(&st, &or, who, POS, st.now), Err(ActorError::Skills(who, MindError::BadYears(-1.0))));
        let p = st.people.get_mut(who).unwrap();
        p.econ.job.as_mut().unwrap().years = None;
        let unknown = SkillId(SkillId::BUILTIN);
        p.mind.learned.insert(unknown, 40);
        assert_eq!(actor_of(&st, &or, who, POS, st.now), Err(ActorError::Skills(who, MindError::UnknownSkill(unknown))));
        let nobody = PersonId(u64::MAX);
        assert_eq!(actor_of(&st, &or, nobody, POS, st.now), Err(ActorError::Unknown(nobody)));
        st.people.get_mut(who).unwrap().mind.learned.remove(&unknown);
        st.people.get_mut(who).unwrap().body = None;
        assert_eq!(actor_of(&st, &or, who, POS, st.now), Err(ActorError::NoBody(who)));
    }

    #[test]
    fn a_scene_actor_has_the_hands_of_the_species() {
        let mut or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        or.model = Some(native_model(&[(78, we_contracts::acts::SpeciesCaps::GRIP_MIN), (79, 0.12)]));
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