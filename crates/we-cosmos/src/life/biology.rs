//! Individual bodies and the body-side gates of actions (s03 3.33, 3.34).
//!
//! All functions are pure. Ages are in the species' own years; `None` means "age unknown": the
//! body is treated as a grown adult.

use super::species::Species;
use super::tables::*;
use crate::error::{CosmosError, CosmosResult};
use serde::{Deserialize, Serialize};
use we_contracts::keys::SpeciesId;
use we_contracts::scales::Sex;
use we_contracts::world::{BodyDraft, LifeStage};
use we_core::math::{self, clamp, round_to};
use we_core::rng::Stream;

/// Life timing of a species: enough to age a body.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timing {
    pub teen_y: f64,
    pub adult_y: f64,
    pub old_y: f64,
    pub life_y: f64,
    /// The template human uses fixed human age bands.
    pub template: bool,
}

impl Timing {
    pub fn of(sp: &Species) -> Timing {
        Timing { teen_y: sp.teen_y, adult_y: sp.adult_y, old_y: sp.old_y, life_y: sp.life_y, template: sp.template }
    }
    /// Timing of a non-template profile: teen = round3(0.6 maturity), adult = maturity,
    /// old = 0.8 lifespan.
    pub fn of_profile(maturity_y: f64, lifespan_y: f64) -> Timing {
        Timing { teen_y: round_to(TEEN * maturity_y, 3), adult_y: maturity_y, old_y: round_to(0.8 * lifespan_y, 2), life_y: lifespan_y, template: false }
    }
    pub fn phase(&self, age: f64) -> Phase {
        if age < self.teen_y {
            Phase::Immature
        } else if age < self.adult_y {
            Phase::Adolescent
        } else {
            Phase::Adult
        }
    }
    /// Stage index 0..=3 (3 = elder).
    pub fn stage_index(&self, age: f64) -> usize {
        if age < self.old_y {
            self.phase(age).index()
        } else {
            3
        }
    }
    pub fn maturity(&self, age: Option<f64>) -> f64 {
        match age {
            None => 1.0,
            Some(a) => clamp(a / self.adult_y, 0.0, 1.0),
        }
    }
    /// Development 0..1 (Python "imprint"), monotone: 0.5 at the start of adolescence, 1 from adulthood.
    pub fn development(&self, age: f64) -> f64 {
        development(self.teen_y, self.adult_y, age)
    }
}

/// Development curve: age < teen: 0.5 max(0, age)/teen; else min(1, 0.5 + 0.5 (age - teen)/(adult - teen)).
pub fn development(teen: f64, adult: f64, age: f64) -> f64 {
    if age < teen {
        0.5 * age.max(0.0) / teen
    } else if adult > teen {
        (0.5 + 0.5 * (age - teen) / (adult - teen)).min(1.0)
    } else {
        1.0
    }
}

/// Development of a non-sapient animal: it matures in about a tenth of its life.
pub fn animal_development(life: f64, age: f64) -> f64 {
    development(0.06 * life, 0.1 * life, age)
}

/// A finite, non-negative age or an error.
pub fn check_age(age: f64) -> CosmosResult<f64> {
    if age.is_finite() && age >= 0.0 {
        Ok(age)
    } else {
        Err(CosmosError::Life("age must be finite and not negative"))
    }
}

pub fn phase(sp: &Species, age: f64) -> Phase {
    Timing::of(sp).phase(age)
}

pub fn stage(sp: &Species, age: f64) -> StageName {
    sp.stages[Timing::of(sp).stage_index(age)]
}

pub fn maturity(sp: &Species, age: Option<f64>) -> f64 {
    Timing::of(sp).maturity(age)
}

/// (mass / 70)^0.25 * max(0.02, maturity^1.5): an adult human is exactly 1.
pub fn brain_power(sp: &Species, age: Option<f64>) -> f64 {
    math::powf(sp.mass_kg / 70.0, 0.25) * math::powf(maturity(sp, age), 1.5).max(0.02)
}

/// A known age below old age in a dormant stage (the pupa).
pub fn is_dormant(sp: &Species, age: Option<f64>) -> bool {
    age.is_some_and(|a| a < sp.old_y && stage(sp, a).is_dormant())
}

pub fn strength(sp: &Species, age: Option<f64>) -> f64 {
    match age {
        None => 1.0,
        Some(a) => math::powf(maturity(sp, age), 1.5).max(0.005) * if a >= sp.old_y { 0.75 } else { 1.0 },
    }
}

/// Pace at an age: 0 for dormant bodies and carried infants of live-bearing land species.
pub fn speed_at(sp: &Species, age: Option<f64>) -> f64 {
    let Some(a) = age else { return sp.speed };
    let m = maturity(sp, age);
    if is_dormant(sp, age) || (m < 0.05 && sp.habitat != Habitat::Water && sp.repro.0 == ReproMode::LiveBirth) {
        return 0.0;
    }
    round_to(sp.speed * (0.15 + 0.85 * math::sqrt(m)) * if a >= sp.old_y { 0.8 } else { 1.0 }, 3)
}

/// sexes[min(len - 1, floor(roll * len))].
pub fn pick_sex(sp: &Species, roll: f64) -> SexName {
    sp.sexes.get(sex_index(sp.sexes.len(), roll)).copied().unwrap_or(SexName::Unisex)
}

/// Index of the sex a unit roll picks among `n` sexes (n = 0 counts as one).
pub fn sex_index(n: usize, roll: f64) -> usize {
    let n = n.max(1);
    ((clamp(roll, 0.0, 1.0) * n as f64).floor() as usize).min(n - 1)
}

/// Age and life span of a new body of a phase from three unit draws.
pub fn body_years(t: &Timing, phase: Phase, u_age: f64, u_span: f64, u_rest: f64) -> (f64, f64) {
    if t.template {
        let (low, high) = match phase {
            Phase::Immature => (0.0, 7.0),
            Phase::Adolescent => (12.0, 18.0),
            Phase::Adult => (20.0, 50.0),
        };
        let age = low + u_age * (high - low);
        (age, (45.0 + 45.0 * u_span).max(age + 1.0 + 20.0 * u_rest))
    } else {
        let (low, high) = match phase {
            Phase::Immature => (0.0, 0.95 * t.teen_y),
            Phase::Adolescent => (t.teen_y, 0.99 * t.adult_y),
            Phase::Adult => (t.adult_y, 0.7 * t.life_y),
        };
        let age = low + u_age * (high - low);
        (age, (t.life_y * (0.7 + 0.6 * u_span)).max(age + t.life_y * (0.02 + 0.2 * u_rest)))
    }
}

/// A drafted body with the species' own sex and stage names (the contract draft is a view).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    pub species_id: SpeciesId,
    pub age_years: f64,
    pub span_years: f64,
    pub sex: SexName,
    /// Index of the sex in the species' list.
    pub sex_index: u8,
    pub stage: StageName,
    /// 0..=3 (3 = elder).
    pub stage_index: u8,
    pub phase: Phase,
}

impl Body {
    /// The contract view. The contract knows two sexes: even indices of the species' sex list
    /// map to female, odd to male; stages map by index (immature bodies below 15 % of maturity
    /// are infants).
    pub fn to_contract(&self, timing: &Timing) -> BodyDraft {
        let stage = match self.stage_index {
            0 if timing.maturity(Some(self.age_years)) < 0.15 => LifeStage::Infant,
            0 => LifeStage::Child,
            1 => LifeStage::Youth,
            2 => LifeStage::Adult,
            _ => LifeStage::Elder,
        };
        BodyDraft {
            species_id: self.species_id,
            age_years: self.age_years,
            span_years: self.span_years,
            sex: if self.sex_index.is_multiple_of(2) { Sex::Female } else { Sex::Male },
            stage,
            phase: self.phase.index() as i32,
        }
    }
}

fn body_of(sp: &Species, sex_roll: f64, age: f64, span: f64) -> Body {
    let t = Timing::of(sp);
    let sex = pick_sex(sp, sex_roll);
    let si = t.stage_index(age);
    Body {
        species_id: sp.id,
        age_years: age,
        span_years: span,
        sex,
        sex_index: sp.sexes.iter().position(|s| *s == sex).unwrap_or(0) as u8,
        stage: sp.stages[si],
        stage_index: si as u8,
        phase: t.phase(age),
    }
}

/// A new body of a phase; deterministic in the stream (draws "age", "span", "rest", "sex").
pub fn draw_body(sp: &Species, phase: Phase, rng: Stream) -> Body {
    let (age, span) = body_years(&Timing::of(sp), phase, rng.unit("age"), rng.unit("span"), rng.unit("rest"));
    body_of(sp, rng.unit("sex"), age, span)
}

/// A young (immature) body.
pub fn young_body(sp: &Species, rng: Stream) -> Body {
    draw_body(sp, Phase::Immature, rng)
}

/// A body of a given sex and age (Python first_body); the span is the species' life or, for a
/// body already older than that, a little past its age.
/// [NEW] Deviation from s03 3.33 (span = life): span = max(life, age + 1), so a requested age
/// past the species' life still gives a living body with a positive remaining span instead of
/// one already past its end.
pub fn body_at(sp: &Species, sex: SexName, age: f64) -> CosmosResult<Body> {
    let age = check_age(age)?;
    let idx = sp.sexes.iter().position(|s| *s == sex).ok_or(CosmosError::Life("the species has no such sex"))?;
    let roll = (idx as f64 + 0.5) / sp.sexes.len() as f64;
    Ok(body_of(sp, roll, age, sp.life_y.max(age + 1.0)))
}

/// Why a body cannot do something.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unable {
    /// The species' body cannot do it at any age.
    BodyUnable,
    /// The body is in a dormant stage.
    Dormant,
    /// The body is too young.
    Immature,
    /// A bad request (non-finite or non-positive load).
    BadRequest,
    /// Every hand is full.
    HandsFull,
    /// Too heavy for this body.
    TooHeavy,
}

/// The body-side precondition of a capability (s03 3.34).
pub fn can(sp: &Species, what: Capability, age: Option<f64>) -> Result<(), Unable> {
    if is_dormant(sp, age) {
        return Err(Unable::Dormant);
    }
    let m = maturity(sp, age);
    let grown = age.is_none_or(|a| phase(sp, a) >= Phase::Adolescent);
    let (body, age_ok) = match what {
        Capability::Fire => (
            sp.fire && sp.grip >= 0.5 && !sp.limits.iter().any(|l| matches!(l, Limit::NoFireUnderwater | Limit::VentsOnly | Limit::ThinAir | Limit::NoGrip)),
            grown,
        ),
        Capability::Write => (sp.grip >= 0.6 && !sp.limited(Limit::NoFineWork), grown),
        Capability::Fly => (sp.habitat == Habitat::Air, grown),
        Capability::Swim => (
            sp.habitat == Habitat::Water || matches!(sp.plan, BodyPlan::Upright | BodyPlan::Furred),
            sp.habitat == Habitat::Water || m >= 0.25,
        ),
        Capability::Dig => (sp.habitat == Habitat::Burrow || sp.grip >= 0.5, m >= 0.25),
        Capability::Run => (
            sp.habitat != Habitat::Water && !sp.limited(Limit::NearlyImmobile) && sp.speed >= 1.0,
            m >= 0.15 && speed_at(sp, age) >= 1.0,
        ),
        Capability::Machines => (sp.tech_cap >= MACHINE_TECH && !sp.limited(Limit::TightTunnels), age.is_none_or(|a| phase(sp, a) == Phase::Adult)),
    };
    if !body {
        Err(Unable::BodyUnable)
    } else if !age_ok {
        Err(Unable::Immature)
    } else {
        Ok(())
    }
}

/// A request to pick up or keep holding a thing.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldRequest {
    pub kg: f64,
    /// Local gravity, g.
    pub gravity_g: f64,
    /// Fine work (needs dexterity and some maturity).
    pub fine: bool,
    pub age: Option<f64>,
    /// Already held, kg.
    pub held_kg: f64,
    /// Items already in hands.
    pub items: u32,
}

impl HoldRequest {
    pub fn new(kg: f64) -> HoldRequest {
        HoldRequest { kg, gravity_g: 1.0, fine: false, age: None, held_kg: 0.0, items: 0 }
    }
}

/// Heaviest total load the body can hold: mass * strength * 0.4 * grip / max(0.5, g).
pub fn hold_limit_kg(sp: &Species, age: Option<f64>, gravity_g: f64) -> f64 {
    sp.mass_kg * strength(sp, age) * 0.4 * sp.grip / gravity_g.max(0.5)
}

/// Can the body hold the thing (checks in the order of s03 3.34).
pub fn can_hold(sp: &Species, req: HoldRequest) -> Result<(), Unable> {
    if !req.kg.is_finite() || req.kg <= 0.0 {
        return Err(Unable::BadRequest);
    }
    if sp.grip < 0.25 || sp.hands < 1 {
        return Err(Unable::BodyUnable);
    }
    if is_dormant(sp, req.age) {
        return Err(Unable::Dormant);
    }
    if req.items >= u32::from(sp.hands) {
        return Err(Unable::HandsFull);
    }
    if req.fine && sp.grip < 0.6 {
        return Err(Unable::BodyUnable);
    }
    if req.fine && maturity(sp, req.age) < 0.3 {
        return Err(Unable::Immature);
    }
    if req.held_kg + req.kg > hold_limit_kg(sp, req.age, req.gravity_g) {
        return Err(Unable::TooHeavy);
    }
    Ok(())
}

/// Individuals arriving from neighbouring areas per hour: 0.0005 * growth * min(2, 70 / life).
pub fn inflow_per_hour(sp: &Species) -> f64 {
    0.0005 * sp.growth * (70.0 / sp.life_y).min(2.0)
}

/// What an individual knows about its own body for free.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnBody {
    pub limbs: LimbLayout,
    pub cover: Cover,
    pub habitat: Habitat,
    /// Sorted.
    pub senses: Vec<Sense>,
    pub signals: Vec<Signal>,
}

pub fn own_body(sp: &Species) -> OwnBody {
    OwnBody { limbs: sp.limbs, cover: sp.cover, habitat: sp.habitat, senses: sp.senses.keys().copied().collect(), signals: sp.comm.clone() }
}

#[cfg(test)]
mod tests {
    use super::super::species::{human, make_species, tests::earthlike};
    use super::*;
    use crate::life::species::biocard;
    use we_core::id::WorldSeed;

    fn bug() -> Species {
        make_species(WorldSeed(1), 9, 0, 0, plan_row(BodyPlan::ManyLegged), &biocard(&earthlike(1, 1)), false)
    }

    #[test]
    fn human_stages_and_development() {
        let h = human();
        assert_eq!(stage(&h, 5.0), StageName::Child);
        assert_eq!(stage(&h, 12.0), StageName::Teen);
        assert_eq!(stage(&h, 18.0), StageName::Adult);
        assert_eq!(stage(&h, 55.0), StageName::Elder);
        let t = Timing::of(&h);
        let ages = [0.0, 3.0, 8.0, 12.0, 15.0, 18.0, 40.0];
        let dev: Vec<f64> = ages.iter().map(|a| t.development(*a)).collect();
        assert_eq!(dev[0], 0.0);
        assert!(dev.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(dev[3], 0.5);
        assert_eq!(dev[5], 1.0);
        assert_eq!(dev[6], 1.0);
        assert!(brain_power(&h, Some(2.0)) < brain_power(&h, Some(30.0)));
        assert_eq!(brain_power(&h, Some(30.0)), 1.0);
        assert_eq!(brain_power(&h, None), 1.0);
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(check_age(bad).is_err());
        }
        assert!(animal_development(10.0, 1.0) >= 1.0 && animal_development(10.0, 0.3) < 0.5);
    }

    #[test]
    fn human_motion_and_strength() {
        let h = human();
        assert_eq!(speed_at(&h, None), 2.0);
        assert_eq!(speed_at(&h, Some(0.5)), 0.0, "carried infant");
        assert!(speed_at(&h, Some(6.0)) > 0.0 && speed_at(&h, Some(6.0)) < speed_at(&h, Some(30.0)));
        assert_eq!(speed_at(&h, Some(30.0)), 2.0);
        assert_eq!(speed_at(&h, Some(60.0)), 1.6);
        assert_eq!(strength(&h, Some(30.0)), 1.0);
        assert_eq!(strength(&h, Some(60.0)), 0.75);
        assert!(strength(&h, Some(1.0)) < 0.05);
        assert_eq!(pick_sex(&h, 0.2), SexName::Female);
        assert_eq!(pick_sex(&h, 0.7), SexName::Male);
        assert_eq!(pick_sex(&h, 1.0), SexName::Male);
    }

    #[test]
    fn gates() {
        let h = human();
        for c in Capability::ALL {
            let want = *c != Capability::Fly;
            assert_eq!(can(&h, *c, None).is_ok(), want, "{c:?}");
        }
        assert_eq!(can(&h, Capability::Fly, None), Err(Unable::BodyUnable));
        assert_eq!(can(&h, Capability::Fire, Some(5.0)), Err(Unable::Immature));
        assert!(can(&h, Capability::Fire, Some(13.0)).is_ok());
        assert_eq!(can(&h, Capability::Machines, Some(15.0)), Err(Unable::Immature));
        assert_eq!(can(&h, Capability::Swim, Some(2.0)), Err(Unable::Immature));
        assert!(can(&h, Capability::Swim, Some(5.0)).is_ok());
        assert_eq!(can(&h, Capability::Run, Some(1.0)), Err(Unable::Immature));
        // The pupa can do nothing.
        let b = bug();
        let pupa_age = 0.5 * (b.teen_y + b.adult_y);
        assert_eq!(stage(&b, pupa_age), StageName::Pupa);
        assert!(is_dormant(&b, Some(pupa_age)) && !is_dormant(&b, None));
        for c in Capability::ALL {
            assert_eq!(can(&b, *c, Some(pupa_age)), Err(Unable::Dormant));
        }
        assert_eq!(speed_at(&b, Some(pupa_age)), 0.0);
        assert_eq!(can_hold(&b, HoldRequest { age: Some(pupa_age), ..HoldRequest::new(0.1) }), Err(Unable::Dormant));
    }

    #[test]
    fn holding() {
        let h = human();
        assert!((hold_limit_kg(&h, None, 1.0) - 28.0).abs() < 1e-9);
        assert!(can_hold(&h, HoldRequest::new(20.0)).is_ok());
        assert_eq!(can_hold(&h, HoldRequest::new(30.0)), Err(Unable::TooHeavy));
        assert_eq!(can_hold(&h, HoldRequest { held_kg: 15.0, ..HoldRequest::new(20.0) }), Err(Unable::TooHeavy));
        assert!(can_hold(&h, HoldRequest { gravity_g: 0.5, ..HoldRequest::new(50.0) }).is_ok());
        assert_eq!(can_hold(&h, HoldRequest { items: 2, ..HoldRequest::new(1.0) }), Err(Unable::HandsFull));
        assert_eq!(can_hold(&h, HoldRequest::new(0.0)), Err(Unable::BadRequest));
        assert_eq!(can_hold(&h, HoldRequest::new(f64::NAN)), Err(Unable::BadRequest));
        assert_eq!(can_hold(&h, HoldRequest { fine: true, age: Some(3.0), ..HoldRequest::new(0.1) }), Err(Unable::Immature));
        let whale = make_species(WorldSeed(1), 9, 0, 0, plan_row(BodyPlan::Cetacean), &biocard(&earthlike(1, 1)), false);
        assert_eq!(can_hold(&whale, HoldRequest::new(1.0)), Err(Unable::BodyUnable));
        assert!(inflow_per_hour(&h) == 0.0005);
        let own = own_body(&h);
        assert_eq!(own.senses, vec![Sense::Sight, Sense::Hearing, Sense::Smell]);
    }

    #[test]
    fn bodies() {
        let h = human();
        let s = Stream::root(WorldSeed(3)).domain(crate::life::species::YOUNG_BODY_DOMAIN);
        for i in 0..200u64 {
            let b = young_body(&h, s.sub(i));
            assert_eq!(b, young_body(&h, s.sub(i)));
            assert!(b.phase == Phase::Immature && b.age_years < 7.0 && b.span_years > b.age_years && b.span_years >= 45.0);
            assert!(matches!(b.sex, SexName::Female | SexName::Male));
            let d = b.to_contract(&Timing::of(&h));
            assert_eq!(d.phase, 0);
            assert!(matches!(d.stage, LifeStage::Infant | LifeStage::Child));
            let a = draw_body(&h, Phase::Adult, s.sub(i));
            assert!((20.0..=50.0).contains(&a.age_years) && a.stage == StageName::Adult);
            let x = bug();
            let y = young_body(&x, s.sub(i));
            assert!(y.age_years < x.adult_y && y.span_years > y.age_years);
        }
        let b = body_at(&h, SexName::Male, 25.0).unwrap();
        assert_eq!((b.sex, b.stage, b.phase, b.span_years), (SexName::Male, StageName::Adult, Phase::Adult, 70.0));
        assert_eq!(b.to_contract(&Timing::of(&h)).sex, Sex::Male);
        assert!(body_at(&h, SexName::Third, 25.0).is_err());
        assert!(body_at(&h, SexName::Male, -1.0).is_err());
        assert!(body_at(&h, SexName::Female, 90.0).unwrap().span_years > 90.0);
    }
}
