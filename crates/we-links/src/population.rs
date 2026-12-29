//! A person of the world as a scene actor: his parents (w2 3.11 link_creatures), his body on the check
//! sheet, his senses, hands, needs, standing and acquaintance.
//!
//! The population of a person's body is that of `we_sim::life::population_of` (heredity of his country,
//! nutrition by its food stock, the climate of the place), read where the person is made. Here:
//! * the parents: always [mother, father]; the stored origin's parents when the person has one,
//!   else the recorded ones (`we_sim::origin::recorded_key`), else the household rule (a head, or
//!   anybody the household points to as its head: the household's mother and father; a son or
//!   daughter: the head and the head's husband or partner, ordered by the head's sex; a brother or sister: the
//!   head's mother and father), every missing place a virtual world ancestor `anc:<key>:m|f`
//!   (`we_sim::origin::parents_of`). Virtual ancestors have deterministic person ids
//!   (`we_sim::det::person_id`), so their heights are fixed draws of the world too.

use crate::scene::{NeedsSnap, Scene, SceneActor, SpeciesBody};
use we_body::body::{Body, StepCtx};
use we_body::needs::{EARTH_DAY_MIN, NORM_WAKE};
use we_body::params::BodyParams;
use we_body::profile::{BodyProfile, Occupation};
use we_checks::CheckError;
use we_contracts::fight::{ActorSheet, SheetCondition};
use we_contracts::perception::{Senses, SensesBodyView, SensesPartFunctions};
use we_contracts::scales::FearState;
use we_contracts::world::SpeciesProfile;
use we_core::gap::Gap;
use we_core::id::{ActorId, PersonId};
use we_core::time::Instant;
use we_perception::senses::observer::{senses_of, SenseTraits};
use we_sim::{Person, Relation, WorldOracles, WorldState};

pub use we_sim::action::{hands_of, native_profile};

/// Natural key of a household member of `head` with one of the relations (lowest id first).
fn member(st: &WorldState, head: Option<PersonId>, rel: &[Relation]) -> Option<String> {
    st.people
        .iter()
        .find(|(_, x)| {
            x.core.head == head
                && head.is_some()
                && x.core.relation.is_some_and(|k| rel.contains(&k))
        })
        .map(|(_, x)| x.core.natural.clone())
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
        Some(Relation::Head) | None => (
            member(st, Some(pid), &[Relation::Mother]),
            member(st, Some(pid), &[Relation::Father]),
        ),
        Some(Relation::Son | Relation::Daughter) => {
            match p.core.head.and_then(|h| st.people.get(h)) {
                Some(h) => {
                    let partner = member(
                        st,
                        p.core.head,
                        &[
                            Relation::Husband,
                            Relation::Wife,
                            Relation::Spouse,
                            Relation::Partner,
                        ],
                    );
                    // the head is the mother unless known to be male (Python: no body -> 'f')
                    if h.core.sex == Some(we_contracts::scales::Sex::Male) {
                        (partner, Some(h.core.natural.clone()))
                    } else {
                        (Some(h.core.natural.clone()), partner)
                    }
                }
                None => (None, None),
            }
        }
        Some(Relation::Brother | Relation::Sister) => (
            member(st, p.core.head, &[Relation::Mother]),
            member(st, p.core.head, &[Relation::Father]),
        ),
        _ => (None, None),
    };
    // a recorded parent wins over the word of the household, which succession changes
    let recorded = |id: Option<PersonId>| {
        id.and_then(|x| we_sim::origin::recorded_key(st, &p.core.natural, x))
    };
    if let Some(m) = recorded(p.core.mother).or(m) {
        out[0] = m;
    }
    if let Some(f) = recorded(p.core.father).or(f) {
        out[1] = f;
    }
    Some(out)
}

/// Person ids of the parents (real persons or virtual ancestors, both deterministic).
pub fn parent_ids(st: &WorldState, pid: PersonId) -> Option<[PersonId; 2]> {
    let [m, f] = parents_of(st, pid)?;
    Some([
        we_sim::det::person_id(st.seed, &m),
        we_sim::det::person_id(st.seed, &f),
    ])
}

/// Occupation of a person for the body rules: the we-sim occupation key read as a we-body
/// occupation (snake_case name), None when it is not one of them.
pub fn body_occupation(st: &WorldState, pid: PersonId) -> Option<Occupation> {
    let key = st.people.get(pid)?.core.occupation.clone()?;
    serde_json::from_value(serde_json::Value::String(key)).ok()
}

/// Puts a body profile on a scene actor: age, sex, height and mass. Non-finite figures are skipped. What
/// his ears and eyes are worth comes from `person_senses`.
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
}

/// The one writer of a world body on a check sheet: blood loss, wounds, exhaustion, core temperature and
/// shivering reserve, and what the body bears now (`state`). On an error nothing changes.
pub fn embody(
    sheet: &mut ActorSheet,
    b: &Body,
    ctx: &StepCtx,
    p: &BodyParams,
) -> Result<(), CheckError> {
    let mut s = sheet.clone();
    if b.blood.lost_l.is_finite() {
        s.blood_lost_l = b.blood.lost_l.max(0.0);
    }
    // Body wounds become sheet wounds (the contract wound keeps the body's extra fields).
    s.wounds = b
        .wounds
        .iter()
        .map(we_contracts::body::Wound::from)
        .collect();
    let key = we_fight::ops::ck("exhausted");
    match b.exhausted_level(ctx, p) {
        0 => {
            s.conditions.remove(&key);
        }
        level => {
            s.conditions.insert(
                key,
                SheetCondition {
                    level,
                    until_s: None,
                },
            );
        }
    }
    let (core, reserve) = (b.thermal.core_c, b.thermal.reserve);
    s.body.core_c = ((core - we_checks::cold::NORMAL_CORE_C).abs() > 1e-6).then_some(core);
    s.body.shiver_reserve = (reserve < 1.0 - 1e-6).then_some(reserve.clamp(0.0, 1.0));
    s.state = Some(we_fight::kernel::state_of(
        &s,
        &b.waking_caps(ctx, p),
        1.0 - b.effort.frac(),
    )?);
    *sheet = s;
    Ok(())
}

/// The functions of eyes, ears and head left by the wounds (w3 3.6.3 `part_functions`); wounds
/// that do not fit the schema are skipped.
pub fn sense_functions(wounds: &[we_body::types::Wound]) -> SensesPartFunctions {
    let fit: Vec<we_body::types::Wound> =
        wounds.iter().filter(|w| w.fits_schema()).cloned().collect();
    let f = we_body::injury::part_functions(&fit);
    SensesPartFunctions {
        eyes: Some(f.eyes),
        ears: Some(f.ears),
        head: Some(f.head),
        ..Default::default()
    }
}

/// The senses of a person (s08 3.9 senses_of): his species, his own acuity and hearing, age, blood
/// alcohol, pain, fatigue, sleep, blood-loss shock, the head under water and the wounded eyes and ears
/// (s06 3.12) of the body. `waking`: as he has them when awake, whatever he does now (a scene keeps the
/// sleep of its actors apart). An error without a body or when the senses refuse the view.
pub fn person_senses(
    who: &Person,
    native: Option<&SpeciesProfile>,
    at: Instant,
    ctx: &StepCtx,
    p: &BodyParams,
    waking: bool,
) -> Result<Senses, String> {
    let b = who.body.as_ref().ok_or_else(|| "no body".to_string())?;
    let nv = b.needs_view(ctx, p);
    let view = SensesBodyView {
        bac_g_l: Some(b.intox.bac_g_l).filter(|x| x.is_finite()),
        pain: Some(b.pain)
            .filter(|x| x.is_finite())
            .map(we_body::pain::pain01),
        arousal: Some(0.0),
        asleep: Some(b.asleep() && !waking),
        age_years: Some(who.core.age_years(at)).filter(|x| x.is_finite()),
        fatigue: Some(f64::from(nv.exhausted.min(3)) / 3.0),
        // A wound has a part, not a side of the head: no eye is reported on its own.
        part_functions: Some(sense_functions(&b.wounds)),
        submerged: Some(b.water.in_water && b.water.head == we_body::types::HeadPos::Under),
        // w3 3.6.3: the shock of the blood-loss share alone (class 2 begins at the 0.15 of
        // the kernel's vital_status), not the cold shock.
        shock: Some(we_body::bleeding::shock_class_of(b.blood.lost_l, b.blood_volume_l()) >= 2),
        ..Default::default()
    };
    let own = b.profile.own_senses().map_err(|e| e.to_string())?;
    let kind = native.map_or_else(SenseTraits::default, SenseTraits::of_species);
    let traits = SenseTraits {
        acuity: own.acuity,
        hearing_loss_db: own.hearing_loss_db,
        ..kind
    };
    senses_of(&view, &traits, None).map_err(|e| e.to_string())
}

/// Puts senses on a scene actor; no hearing loss figure = deaf.
pub fn put_senses(x: &mut SceneActor, s: &Senses) {
    x.sight = s.sight;
    x.lux_factor = s.lux_factor;
    x.hearing_loss_db = s.hearing_loss_db.unwrap_or(f64::INFINITY);
}

/// \[NEW\] Puts the breathing of a body on a scene actor: how hard he breathes after what he has done
/// (`we_body::exertion::breath` over his spent effort), whether he holds his breath, whether it is hoarse. The host
/// calls it whenever the scene copy follows the body.
pub fn put_breath(x: &mut SceneActor, b: &Body, p: &BodyParams) {
    use we_body::types::AirwayState as A;
    x.breath_held = b.airway == A::Held;
    x.hoarse = matches!(b.airway, A::Gasping | A::Choking | A::Coughing);
    let apnea = matches!(b.airway, A::Held | A::None);
    x.breath = we_body::exertion::breath(&b.effort, None, apnea, p);
}

/// Hunger, thirst and sleep debt of a body as the scene keeps them.
pub fn needs_snap(b: &Body, ctx: &StepCtx, p: &BodyParams) -> NeedsSnap {
    let nv = b.needs_view(ctx, p);
    NeedsSnap {
        hunger: (nv.hunger_pm / 1000.0).clamp(0.0, 1.0),
        thirst: (nv.thirst_pm / 1000.0).clamp(0.0, 1.0),
        sleep_debt_h: sleep_debt_h(nv.awake_min, ctx.day_min),
    }
}

/// Which of the hands of a body are lost now, right first (true = its arm bears nothing); `hands` = how
/// many his species has.
pub fn lost_hands(b: &Body, hands: usize) -> Vec<bool> {
    b.hands_work().iter().take(hands).map(|w| !w).collect()
}

/// Puts a person's standing on a scene actor, the inputs of the status rule (w2 3.9): occupation,
/// monthly income (the unit of `SiteState::ref_income`, which gives the median) and the rank of the
/// squad he serves in. The income is the person's own (`Econ.income`: wage or dues), not that of the
/// household; zero adds no income term to the status. The rank is numbered as `social::post_of`
/// reads it (w1 3.22.4: Sergeant = Ten, Captain = Hundred; a private has no post), and what gives him the
/// power to command (`social::commands`): a private has none. Whether he lives in the built-up part of
/// his settlement is his own record (`PersonCore.in_town`).
pub fn apply_standing(a: &mut SceneActor, p: &we_sim::Person) {
    use we_sim::polity::Rank;
    a.job = p.core.occupation.clone();
    a.income = Some(p.econ.income.0 as f64);
    a.rank = match p.ext.squad.as_ref().map(|s| s.rank) {
        None | Some(Rank::Private) => 0,
        Some(Rank::Sergeant) => 1,
        Some(Rank::Captain) => 2,
    };
    a.command_power = f64::from(a.rank);
    a.in_town = Some(p.core.in_town);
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
    #[error("body of {0:?}: {1}")]
    Body(PersonId, String),
}

/// \[NEW\] (spec-mind-perc:F4) The fear state a person is in at `at` from its stored fear
/// (`mind.fear`, 0..100, halving every 10 minutes): the heaviest state whose arousal bound
/// (`arousal_fear_level`, 0.7 / 0.9 = 70 / 90) the fear reaches. The hazard writers store at least
/// the bound of panic for who panics, so that minute reads back as Panic.
pub fn felt_fear(p: &Person, or: &WorldOracles, at: Instant) -> FearState {
    let fear = p.mind.fear.at(at.minute().0, &or.mind.morale);
    let level = &or.body.cfg.arousal_fear_level;
    FearState::ALL
        .iter()
        .rev()
        .copied()
        .find(|f| level.get(f).is_some_and(|x| fear >= 100.0 * x))
        .unwrap_or(FearState::Steady)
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
        let Some(p) = a.person().and_then(|pid| st.people.get(pid)) else {
            continue;
        };
        let (Some(b), Some(start)) = (p.body.as_ref(), p.body_min(s.start)) else {
            continue;
        };
        if b.asleep() {
            s.body.asleep_min.insert(a, start - b.needs.sleep.since);
        } else {
            s.body.asleep_min.remove(&a);
        }
    }
}

/// Whom each person of the scene knows by name, with their last meeting, from the world's acquaintance.
/// The host calls it where it loads the ties: at the open and after a newcomer.
pub fn load_known(s: &mut Scene, st: &WorldState, now: Instant) {
    let ids: Vec<PersonId> = s.actors.keys().filter_map(|a| a.person()).collect();
    for a in &ids {
        let known = ids
            .iter()
            .filter_map(|b| {
                Some((
                    ActorId::Person(*b),
                    Instant::at_minute(we_sim::acquaintance::last_met(st, *a, *b, now.minute().0)?),
                ))
            })
            .collect();
        if let Some(x) = s.actors.get_mut(&ActorId::Person(*a)) {
            x.known = known;
        }
    }
}

/// A scene actor of a world person (we-world request 4, w3 3.2). It reads the body as it stands and
/// steps nothing, so the host first steps the body to the world's now: outside scenes a body lags at
/// its last daily tick, and its sleep and blood alcohol are those of that minute. Standing at 'pos',
/// with the stored body profile (age, sex, height, mass), the body on his sheet ([`embody`]), the senses
/// he has awake ([`person_senses`]), the body's posture, sleep, pain,
/// needs (hunger, thirst, sleep debt), blood alcohol, life, consciousness, blood loss and wounds, the
/// occupation, the mind's skill sheet, the languages and the fear state of the stored fear
/// ([`felt_fear`]) at `first`, the actor's first moment: a scene never lowers a fear state, so a fear
/// that calms before a scene that starts later is not brought in. Scene placement (facing,
/// side, group), gear, ties and acquaintance are the host's (they come from the scene spec and the item
/// and tie books), and so is the call of `load_sleep` once he is in the scene. So are the walk, run and swim
/// speeds: they need the ground, the light and the posture of the scene, which a person alone does not
/// have. They are None (unknown, not the figures of the bare `SceneActor::person`) until the host reads
/// them from the body in the scene. The hands, the
/// signals, the senses, the fire and what the body can do are those of the species; a lost hand holds
/// nothing (`SceneActor.lost_hands`). The income and rank come from `apply_standing`. A person whose skills cannot be
/// read (bad job years, an unknown learned skill), or whose body cannot be read, is an error: he never
/// plays as an unskilled or a sound one. The
/// gap is a species the biosphere does not list (`native_profile`): the host reports it.
pub fn actor_of(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    pos: we_core::geo::Xy,
    first: Instant,
) -> Result<(SceneActor, Option<Gap>), ActorError> {
    let p = st.people.get(pid).ok_or(ActorError::Unknown(pid))?;
    let b = p.body.as_ref().ok_or(ActorError::NoBody(pid))?;
    let years = p.econ.job.as_ref().and_then(|j| j.years);
    let skills = we_mind::mind::skills::skill_sheet(
        st.seed,
        pid,
        p.core.occupation.as_deref(),
        years,
        &p.mind.learned,
    )
    .map_err(|e| ActorError::Skills(pid, e))?;
    let mut a = SceneActor::person(ActorId::Person(pid), pos);
    a.world_body = true;
    (a.walk_ms, a.run_ms, a.swim_ms) = (None, None, None);
    let (native, gap) = match native_profile(st, or, pid) {
        Ok(sp) => (sp, None),
        Err(g) => (None, Some(g)),
    };
    if let Some(sp) = native {
        a.hands = vec![None; usize::from(hands_of(sp))];
        let card = we_cosmos::life::service::species_card(sp, p.core.age_years(st.now));
        a.species = Some(SpeciesBody {
            profile: sp.clone(),
            card,
        });
    }
    a.lost_hands = lost_hands(b, a.hands.len());
    a.hands = vec![None; a.lost_hands.iter().filter(|l| !**l).count()];
    apply_profile(&mut a, &b.profile);
    a.posture = b.posture;
    a.asleep = b.asleep();
    // \[NEW\] Nobody sleeps on his feet.
    if a.asleep && a.posture == we_contracts::scales::Posture::Stand {
        a.posture = we_contracts::scales::Posture::LieUp;
    }
    a.pain = we_body::pain::pain01(b.pain);
    let ctx = st.step_ctx(pid, st.now);
    embody(&mut a.sheet, b, &ctx, &or.body).map_err(|e| ActorError::Body(pid, e.to_string()))?;
    a.needs = Some(needs_snap(b, &ctx, &or.body));
    let senses = person_senses(p, native, st.now, &ctx, &or.body, true)
        .map_err(|e| ActorError::Body(pid, e))?;
    put_senses(&mut a, &senses);
    if b.intox.bac_g_l.is_finite() {
        a.bac_g_l = b.intox.bac_g_l.max(0.0);
    }
    put_breath(&mut a, b, &or.body);
    a.alive = b.vit.alive;
    a.unconscious = b.vit.loc_cause.is_some();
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
    fn world_of(
        set: impl FnOnce(&mut we_body::body::Body, f64),
    ) -> (WorldState, we_sim::WorldOracles, PersonId) {
        let or = we_sim::WorldOracles::bare();
        let (mut st, _) = world();
        let site = SiteId {
            cell: CellId(0),
            nth: 0,
        };
        st.sites.insert(
            site,
            we_sim::state::SiteState::new(site, 45.0, 10.0, start(), 1440),
        );
        let who = st
            .add_person(&or, we_sim::PersonInit::new("sleeper", site))
            .expect("a person")
            .0;
        let b = st
            .people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .expect("a body");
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
        (0..200)
            .filter(|_| crate::body::wake_check(s, id, db, None, false))
            .count()
    }

    #[test]
    fn a_drunk_and_sleepless_sleeper_is_harder_to_wake() {
        // awake for 60 h, then asleep for half an hour, 1.5 g/L
        let (st, or, who) = world_of(|b, now| {
            b.needs.sleep = SleepAnchor::awake(now - 30.0 - 60.0 * 60.0, s_norm()).apply_sleep(
                now - 30.0,
                480.0,
                None,
            );
            b.intox.bac_g_l = 1.5;
        });
        let (mut s, id) = cast(&st, &or, who);
        let a = &s.actors[&id];
        assert!(a.asleep);
        assert_eq!(a.bac_g_l, 1.5);
        assert_eq!(
            crate::body::sleep_level(a.needs.as_ref()),
            2,
            "{:?}",
            a.needs
        );
        assert!((s.body.asleep_min[&id] - 30.0).abs() < 1e-6);
        assert_eq!(sleep_stage(s.body.asleep_min[&id]), SleepStage::N3);

        // the same person after a normal day, just dozed off, sober
        let (st, or, who) = world_of(|b, now| {
            b.needs.sleep =
                SleepAnchor::awake(now - NORM_WAKE, s_norm()).apply_sleep(now, 480.0, None);
        });
        let (mut rested, rid) = cast(&st, &or, who);
        let a = &rested.actors[&rid];
        assert!(a.asleep);
        assert_eq!(
            (a.bac_g_l, crate::body::sleep_level(a.needs.as_ref())),
            (0.0, 0)
        );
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
        for (awake_h, level) in [
            (19.0, 0),
            (20.0, 1),
            (28.0, 2),
            (30.0, 2),
            (40.0, 3),
            (52.0, 4),
            (72.0, 5),
        ] {
            let (st, or, who) = world_of(|b, now| {
                b.needs.sleep = SleepAnchor::awake(now - awake_h * 60.0, s_norm())
                    .apply_sleep(now, 480.0, None);
            });
            let (s, id) = cast(&st, &or, who);
            let a = &s.actors[&id];
            assert!(a.asleep);
            assert_eq!(
                crate::body::sleep_level(a.needs.as_ref()),
                level,
                "{awake_h} h awake: {:?}",
                a.needs
            );
        }
        // on a day twice as long the thresholds are twice as far
        for (awake_h, level) in [(38.0, 0), (40.0, 1), (60.0, 2), (104.0, 4)] {
            let n = crate::scene::NeedsSnap {
                sleep_debt_h: sleep_debt_h(awake_h * 60.0, 2880.0),
                ..Default::default()
            };
            assert_eq!(
                crate::body::sleep_level(Some(&n)),
                level,
                "{awake_h} h awake on a 48 h day"
            );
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
        let b = st
            .people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .expect("a body");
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
        assert!(
            lag > 10.0 * 1440.0,
            "the fold leaves the body {lag} min behind"
        );
        b.needs.sleep = SleepAnchor::awake(b.now_min() - NORM_WAKE, s_norm()).apply_sleep(
            b.now_min() - 60.0,
            480.0,
            None,
        );
        assert!(b.asleep());
        let (mut s, id) = cast(&st, &or, who);
        s.start = st.now;
        load_sleep(&mut s, &st);
        let slept = s.body.asleep_min[&id];
        assert!(
            (slept - 60.0 - since_step).abs() < 1e-3,
            "{slept} min asleep"
        );
    }

    /// spec-mind-perc:F4: an actor built from a world person has the state of its stored fear at its
    /// first moment, while the body is that of the world's now.
    #[test]
    fn an_actor_brings_the_stored_fear_of_its_first_moment() {
        let or = WorldOracles::bare();
        let (mut st, _) = world();
        let site = SiteId {
            cell: CellId(0),
            nth: 0,
        };
        st.sites
            .insert(site, we_sim::SiteState::new(site, 45.0, 0.0, start(), 1440));
        let [scared, calm] = ["scared", "calm"].map(|k| {
            st.add_person(&or, we_sim::PersonInit::new(k, site))
                .unwrap()
                .0
        });
        let mind = &mut st.people.get_mut(scared).unwrap().mind;
        we_mind::effects::raise_fear(mind, scared, st.now.minute().0, 90.0, &or.mind);
        let actor = |p: PersonId, min: i64| {
            actor_of(
                &st,
                &or,
                p,
                Xy::new(1.0, 2.0),
                st.now.saturating_add(Span::minutes(min)),
            )
            .unwrap()
            .0
        };
        assert_eq!(
            (actor(scared, 0).fear, actor(calm, 0).fear),
            (FearState::Panic, FearState::Steady)
        );
        // 90 halves every 10 min: 73 after 3 min, 1.4 after an hour
        assert_eq!(
            (actor(scared, 3).fear, actor(scared, 60).fear),
            (FearState::Shaken, FearState::Steady)
        );
        assert_eq!(
            actor(scared, 60).needs,
            actor(scared, 0).needs,
            "the body is read at the world's now"
        );
    }

    /// A world with one settlement and a smith of 30.
    fn smith(or: &WorldOracles) -> (WorldState, PersonId) {
        let (mut st, _) = world();
        let site = SiteId {
            cell: CellId(0),
            nth: 0,
        };
        st.sites.insert(
            site,
            we_sim::state::SiteState::new(site, 45.0, 10.0, st.now, 1440),
        );
        let init = we_sim::PersonInit {
            age: Some(30.0),
            occupation: Some("smith".into()),
            ..we_sim::PersonInit::new("population.smith", site)
        };
        let who = st.add_person(or, init).unwrap().0;
        (st, who)
    }

    /// A skill sheet the mind refuses is an error that names the person and the reason, not a silent
    /// actor without skills.
    #[test]
    fn a_refused_skill_sheet_is_an_error_not_an_actor_without_skills() {
        let or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        assert!(!actor_of(&st, &or, who, POS, st.now)
            .unwrap()
            .0
            .sheet
            .skills
            .is_empty());
        st.people
            .get_mut(who)
            .unwrap()
            .econ
            .job
            .as_mut()
            .expect("a smith has a job")
            .years = Some(-1.0);
        assert_eq!(
            actor_of(&st, &or, who, POS, st.now),
            Err(ActorError::Skills(who, MindError::BadYears(-1.0)))
        );
        let p = st.people.get_mut(who).unwrap();
        p.econ.job.as_mut().unwrap().years = None;
        let unknown = SkillId(SkillId::BUILTIN);
        p.mind.learned.insert(unknown, 40);
        assert_eq!(
            actor_of(&st, &or, who, POS, st.now),
            Err(ActorError::Skills(who, MindError::UnknownSkill(unknown)))
        );
        let nobody = PersonId(u64::MAX);
        assert_eq!(
            actor_of(&st, &or, nobody, POS, st.now),
            Err(ActorError::Unknown(nobody))
        );
        st.people
            .get_mut(who)
            .unwrap()
            .mind
            .learned
            .remove(&unknown);
        st.people.get_mut(who).unwrap().body = None;
        assert_eq!(
            actor_of(&st, &or, who, POS, st.now),
            Err(ActorError::NoBody(who))
        );
    }

    #[test]
    fn a_scene_actor_has_the_hands_of_the_species() {
        let mut or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        or.model = Some(native_model(&[
            (78, we_contracts::acts::SpeciesCaps::GRIP_MIN),
            (79, 0.12),
        ]));
        let mut built = |or: &WorldOracles, species: Option<SpeciesId>| {
            st.people.get_mut(who).unwrap().core.species = species;
            let (a, gap) = actor_of(&st, or, who, POS, st.now).unwrap();
            (
                a.hands,
                a.species.map(|x| x.profile.species_id),
                gap.map(|g| g.code.to_string()),
            )
        };
        let two = vec![None, None];
        assert_eq!(
            built(&or, Some(SpeciesId(79))),
            (vec![], Some(SpeciesId(79)), None),
            "a body that cannot grip has no hands"
        );
        assert_eq!(
            built(&or, Some(SpeciesId(78))),
            (two.clone(), Some(SpeciesId(78)), None)
        );
        // The template human needs no row in the biosphere; another missing species is a gap.
        assert_eq!(built(&or, Some(HUMAN_SPECIES)), (two.clone(), None, None));
        assert_eq!(built(&or, None), (two.clone(), None, None));
        assert_eq!(
            built(&or, Some(SpeciesId(99))),
            (two.clone(), None, Some("world.dispatch.species".into()))
        );
        // A bare world has no biosphere to read.
        or.model = None;
        assert_eq!(built(&or, Some(SpeciesId(79))), (two, None, None));
    }

    /// The checks of a person in a scene roll on his body: alcohol, a hurt arm, lost blood and weariness
    /// come with him, once each.
    #[test]
    fn the_sheet_bears_what_the_body_bears() {
        use we_checks::Capacities;
        use we_core::id::WoundId;
        use we_core::scale::BodyPart;
        let or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        {
            let b = st
                .people
                .get_mut(who)
                .and_then(|p| p.body.as_mut())
                .expect("a body");
            b.intox.bac_g_l = 2.5;
            b.blood.lost_l = 1.0;
            b.effort.w_bal_j = 0.0;
            let cut = we_body::types::Wound::new(
                WoundId(1),
                BodyPart::RightArm,
                we_contracts::scales::WoundKind::Cut,
                3,
                0.0,
                b.now(),
            );
            b.wounds.push(cut);
        }
        let figures = |c: &Capacities| {
            [
                c.strength,
                c.speed,
                c.reaction,
                c.agility,
                c.fine,
                c.endurance,
                c.speech,
                c.cognition,
                c.vision,
                c.hearing,
            ]
        };
        let rolled = |sheet: &ActorSheet| {
            figures(&we_checks::actor::capacities(
                &we_fight::kernel::actor_of(sheet).expect("a sound sheet"),
            ))
        };
        let (mut a, _) = actor_of(&st, &or, who, POS, st.now).expect("an actor");
        let b = st
            .people
            .get(who)
            .and_then(|p| p.body.as_ref())
            .expect("a body");
        let body = figures(&b.waking_caps(&st.step_ctx(who, st.now), &or.body));
        for (n, (x, y)) in rolled(&a.sheet).into_iter().zip(body).enumerate() {
            assert!((x - y).abs() < 1e-9, "capacity {n}: sheet {x}, body {y}");
        }
        // a wound of the scene itself comes on top
        let before = rolled(&a.sheet)[0];
        a.sheet.wounds.push(we_contracts::body::Wound::new(
            we_contracts::keys::WoundId(9),
            Some(BodyPart::LeftArm),
            we_contracts::scales::WoundKind::Cut,
            3,
            st.now,
        ));
        assert!(rolled(&a.sheet)[0] < before);
    }

    /// His eyes and ears come from the body: alcohol dims the sight, a ruined head leaves neither, and a
    /// deaf man is deaf after a save too.
    #[test]
    fn the_senses_of_an_actor_are_those_of_his_body() {
        use we_core::id::WoundId;
        use we_core::scale::BodyPart;
        let or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        let built = |st: &WorldState| actor_of(st, &or, who, POS, st.now).expect("an actor").0;
        let sober = built(&st);
        assert!(sober.sight > 0.0 && sober.hearing_loss_db.is_finite());
        st.people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .intox
            .bac_g_l = 2.0;
        let drunk = built(&st);
        assert!(
            (drunk.sight / sober.sight - 0.8).abs() < 1e-9,
            "{} against {}",
            drunk.sight,
            sober.sight
        );
        let b = st
            .people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .expect("a body");
        let blow = we_body::types::Wound::new(
            WoundId(1),
            BodyPart::Head,
            we_contracts::scales::WoundKind::Blunt,
            5,
            0.0,
            b.now(),
        );
        b.wounds.push(blow);
        let hurt = built(&st);
        assert_eq!((hurt.sight, hurt.ear_loss_db()), (0.0, None));
        let back: SceneActor =
            serde_json::from_str(&serde_json::to_string(&hurt).expect("text")).expect("an actor");
        assert_eq!(back, hurt);
    }

    /// A lost arm brings one hand less into the scene, and it is known which.
    #[test]
    fn a_lost_arm_is_a_lost_hand() {
        use we_core::id::WoundId;
        use we_core::scale::BodyPart;
        let or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        let whole = actor_of(&st, &or, who, POS, st.now).expect("an actor").0;
        assert_eq!(
            (whole.hands, whole.lost_hands),
            (vec![None, None], vec![false, false])
        );
        let b = st
            .people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .expect("a body");
        let cut = we_body::types::Wound::new(
            WoundId(1),
            BodyPart::RightArm,
            we_contracts::scales::WoundKind::Cut,
            5,
            0.0,
            b.now(),
        );
        b.wounds.push(cut);
        let hurt = actor_of(&st, &or, who, POS, st.now).expect("an actor").0;
        assert_eq!(
            (hurt.hands, hurt.lost_hands),
            (vec![None], vec![true, false])
        );
    }

    /// The scene copy of who knows whom is the world's: an introduction shows, a stranger stays one.
    #[test]
    fn the_acquaintance_of_the_world_comes_into_the_scene() {
        let or = WorldOracles::bare();
        let (mut st, who) = smith(&or);
        let site = st.people.get(who).unwrap().core.site;
        let [met, stranger] = ["met", "stranger"].map(|k| {
            st.add_person(&or, we_sim::PersonInit::new(k, site))
                .unwrap()
                .0
        });
        let min = st.now.minute().0;
        st.acquainted.acquaint(who, met, min);
        let mut s = scene("acquaintance");
        for p in [who, met, stranger] {
            let a = actor_of(&st, &or, p, POS, st.now).unwrap().0;
            s.actors.insert(a.id, a);
        }
        load_known(&mut s, &st, st.now);
        let known = |p: PersonId| s.actors[&ActorId::Person(p)].known.clone();
        assert_eq!(
            known(who).get(&ActorId::Person(met)),
            Some(&Instant::at_minute(min))
        );
        assert!(!known(who).contains_key(&ActorId::Person(stranger)) && known(stranger).is_empty());
    }
}
