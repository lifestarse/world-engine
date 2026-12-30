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
use we_contracts::world::{BodyDraft, LifeStage, FINE_GRIP};
use we_core::math::{self, clamp, round_to};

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
        Timing {
            teen_y: sp.teen_y,
            adult_y: sp.adult_y,
            old_y: sp.old_y,
            life_y: sp.life_y,
            template: sp.template,
        }
    }
    /// Timing of a non-template profile: teen = round3(0.6 maturity), adult = maturity,
    /// old = 0.8 lifespan.
    pub fn of_profile(maturity_y: f64, lifespan_y: f64) -> Timing {
        Timing {
            teen_y: round_to(TEEN * maturity_y, 3),
            adult_y: maturity_y,
            old_y: round_to(0.8 * lifespan_y, 2),
            life_y: lifespan_y,
            template: false,
        }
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

/// (mass / 70)^0.25 * max(0.02, maturity^1.5): an adult human is exactly 1. The one formula, for a
/// species record and for a contract profile alike.
pub fn brain_power(mass_kg: f64, maturity: f64) -> f64 {
    math::powf(mass_kg / 70.0, 0.25) * math::powf(maturity, 1.5).max(0.02)
}

/// A known age below old age in a dormant stage (the pupa).
pub fn is_dormant(sp: &Species, age: Option<f64>) -> bool {
    age.is_some_and(|a| a < sp.old_y && stage(sp, a).is_dormant())
}

pub fn strength(sp: &Species, age: Option<f64>) -> f64 {
    match age {
        None => 1.0,
        Some(a) => {
            math::powf(maturity(sp, age), 1.5).max(0.005) * if a >= sp.old_y { 0.75 } else { 1.0 }
        }
    }
}

/// Pace of a growing or old body as a share of the grown one: 0.15 + 0.85 sqrt(maturity), x0.8 in old age.
pub fn pace_share(t: &Timing, age: f64) -> f64 {
    (0.15 + 0.85 * math::sqrt(t.maturity(Some(age)))) * if age >= t.old_y { 0.8 } else { 1.0 }
}

/// Least maturity to run.
pub const RUN_MATURITY: f64 = 0.15;
/// Least maturity to swim, of a body that does not live in the water.
pub const SWIM_MATURITY: f64 = 0.25;
/// Least pace to run, on the scale where the human has 2 (`Species::speed`).
pub const RUN_SPEED: f64 = 1.0;

/// Pace at an age: 0 for dormant bodies and carried infants of live-bearing land species.
pub fn speed_at(sp: &Species, age: Option<f64>) -> f64 {
    let Some(a) = age else { return sp.speed };
    let m = maturity(sp, age);
    if is_dormant(sp, age)
        || (m < 0.05 && sp.habitat != Habitat::Water && sp.repro.0 == ReproMode::LiveBirth)
    {
        return 0.0;
    }
    round_to(
        sp.speed * (0.15 + 0.85 * math::sqrt(m)) * if a >= sp.old_y { 0.8 } else { 1.0 },
        3,
    )
}

/// Index of the sex a unit roll picks among `n` sexes: min(n - 1, floor(roll * n)) (n = 0 counts
/// as one).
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
        (
            age,
            (t.life_y * (0.7 + 0.6 * u_span)).max(age + t.life_y * (0.02 + 0.2 * u_rest)),
        )
    }
}

/// The contract draft of a body of an age. `sex_index` is an index into the species' sexes: the
/// contract knows two, so even indices map to female, odd to male. Stages map by index (immature
/// bodies below 15 % of maturity are infants).
pub fn body_draft(
    species_id: SpeciesId,
    t: &Timing,
    age_years: f64,
    span_years: f64,
    sex_index: usize,
) -> BodyDraft {
    let stage = match t.stage_index(age_years) {
        0 if t.maturity(Some(age_years)) < 0.15 => LifeStage::Infant,
        0 => LifeStage::Child,
        1 => LifeStage::Youth,
        2 => LifeStage::Adult,
        _ => LifeStage::Elder,
    };
    BodyDraft {
        species_id,
        age_years,
        span_years,
        sex: if sex_index.is_multiple_of(2) {
            Sex::Female
        } else {
            Sex::Male
        },
        stage,
        phase: t.phase(age_years).index() as i32,
    }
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

/// Can a body of the land swim: it has limbs to row with and no shell that pulls it down.
fn floats(sp: &Species) -> bool {
    sp.habitat == Habitat::Land
        && sp.limbs.legs > 0
        && !matches!(
            sp.cover,
            Cover::BonyPlates | Cover::ChitinCarapace | Cover::SegmentedCarapace | Cover::Chitin
        )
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
            sp.fire
                && sp.grip >= 0.5
                && !sp.limits.iter().any(|l| {
                    matches!(
                        l,
                        Limit::NoFireUnderwater | Limit::VentsOnly | Limit::ThinAir | Limit::NoGrip
                    )
                }),
            grown,
        ),
        Capability::Write => (
            sp.grip >= FINE_GRIP && !sp.limited(Limit::NoFineWork),
            grown,
        ),
        Capability::Fly => (sp.habitat == Habitat::Air, grown),
        Capability::Swim => (
            sp.habitat == Habitat::Water || floats(sp),
            sp.habitat == Habitat::Water || m >= SWIM_MATURITY,
        ),
        Capability::Dig => (sp.habitat == Habitat::Burrow || sp.grip >= 0.5, m >= 0.25),
        Capability::Run => (
            sp.habitat != Habitat::Water
                && !sp.limited(Limit::NearlyImmobile)
                && sp.speed >= RUN_SPEED,
            m >= RUN_MATURITY && speed_at(sp, age) >= RUN_SPEED,
        ),
        Capability::Machines => (
            sp.tech_cap >= MACHINE_TECH && !sp.limited(Limit::TightTunnels),
            age.is_none_or(|a| phase(sp, a) == Phase::Adult),
        ),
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
    /// Coarse work of an adult with empty hands, under the gravity of the place.
    pub fn new(kg: f64, gravity_g: f64) -> HoldRequest {
        HoldRequest {
            kg,
            gravity_g,
            fine: false,
            age: None,
            held_kg: 0.0,
            items: 0,
        }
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
    if req.fine && sp.grip < FINE_GRIP {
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
    pub limbs: Limbs,
    pub cover: Cover,
    pub habitat: Habitat,
    /// Sorted.
    pub senses: Vec<Sense>,
    pub signals: Vec<Signal>,
}

pub fn own_body(sp: &Species) -> OwnBody {
    OwnBody {
        limbs: sp.limbs,
        cover: sp.cover,
        habitat: sp.habitat,
        senses: sp.senses.keys().copied().collect(),
        signals: sp.comm.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::species::{human, make_species, tests::earthlike};
    use super::super::tree::tests::kind;
    use super::*;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    /// A shelled walker with many young: it has a pupa.
    fn bug() -> Species {
        let k = kind(20.0, |t| {
            (t.dry, t.lungs, t.shell, t.grip) = (1.0, 1.0, 0.6, 0.8);
            (t.pairs, t.free, t.ln_quotient) = (4, 1, 1.4);
        });
        make_species(&k, &earthlike(1, 1))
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
        let power = |age| brain_power(h.mass_kg, maturity(&h, age));
        assert!(power(Some(2.0)) < power(Some(30.0)));
        assert_eq!(power(Some(30.0)), 1.0);
        assert_eq!(power(None), 1.0);
        assert_eq!(power(Some(0.0)), 0.02, "the floor of a newborn");
        assert!((brain_power(70.0 * 16.0, 1.0) - 2.0).abs() < 1e-12);
        assert!((brain_power(70.0, 0.25) - 0.125).abs() < 1e-12);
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
        assert!(
            speed_at(&h, Some(6.0)) > 0.0 && speed_at(&h, Some(6.0)) < speed_at(&h, Some(30.0))
        );
        assert_eq!(speed_at(&h, Some(30.0)), 2.0);
        assert_eq!(speed_at(&h, Some(60.0)), 1.6);
        assert_eq!(strength(&h, Some(30.0)), 1.0);
        assert_eq!(strength(&h, Some(60.0)), 0.75);
        assert!(strength(&h, Some(1.0)) < 0.05);
        let sexes = sexes_of(h.sex_system);
        let sex = |roll| sexes[sex_index(sexes.len(), roll)];
        assert_eq!(sex(0.2), SexName::Female);
        assert_eq!(sex(0.7), SexName::Male);
        assert_eq!(sex(1.0), SexName::Male);
        assert_eq!(
            [0.0, 0.3, 0.5, 0.99].map(|roll| sex_index(4, roll)),
            [0, 1, 2, 3]
        );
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
        assert_eq!(
            can(&h, Capability::Machines, Some(15.0)),
            Err(Unable::Immature)
        );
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
        assert_eq!(
            can_hold(
                &b,
                HoldRequest {
                    age: Some(pupa_age),
                    ..HoldRequest::new(0.1, 1.0)
                }
            ),
            Err(Unable::Dormant)
        );
    }

    #[test]
    fn holding() {
        let h = human();
        assert!((hold_limit_kg(&h, None, 1.0) - 28.0).abs() < 1e-9);
        assert!(can_hold(&h, HoldRequest::new(20.0, 1.0)).is_ok());
        assert_eq!(
            can_hold(&h, HoldRequest::new(30.0, 1.0)),
            Err(Unable::TooHeavy)
        );
        assert_eq!(
            can_hold(&h, HoldRequest::new(20.0, 2.0)),
            Err(Unable::TooHeavy),
            "the same load on a heavier planet"
        );
        assert_eq!(
            can_hold(
                &h,
                HoldRequest {
                    held_kg: 15.0,
                    ..HoldRequest::new(20.0, 1.0)
                }
            ),
            Err(Unable::TooHeavy)
        );
        assert!(can_hold(&h, HoldRequest::new(50.0, 0.5)).is_ok());
        assert_eq!(
            can_hold(
                &h,
                HoldRequest {
                    items: 2,
                    ..HoldRequest::new(1.0, 1.0)
                }
            ),
            Err(Unable::HandsFull)
        );
        assert_eq!(
            can_hold(&h, HoldRequest::new(0.0, 1.0)),
            Err(Unable::BadRequest)
        );
        assert_eq!(
            can_hold(&h, HoldRequest::new(f64::NAN, 1.0)),
            Err(Unable::BadRequest)
        );
        assert_eq!(
            can_hold(
                &h,
                HoldRequest {
                    fine: true,
                    age: Some(3.0),
                    ..HoldRequest::new(0.1, 1.0)
                }
            ),
            Err(Unable::Immature)
        );
        let whale = kind(5000.0, |t| {
            (t.lungs, t.bone, t.warm, t.pairs) = (1.0, 1.0, 1.0, 2)
        });
        let whale = make_species(&whale, &earthlike(1, 1));
        assert_eq!(
            can_hold(&whale, HoldRequest::new(1.0, 1.0)),
            Err(Unable::BodyUnable)
        );
        assert!(inflow_per_hour(&h) == 0.0005);
        let own = own_body(&h);
        assert_eq!(own.senses, vec![Sense::Sight, Sense::Hearing, Sense::Smell]);
    }

    #[test]
    fn drawn_years() {
        let s = Stream::root(WorldSeed(3)).domain(crate::life::species::YOUNG_BODY_DOMAIN);
        let (h, x) = (Timing::of(&human()), Timing::of(&bug()));
        for i in 0..200u64 {
            let rng = s.sub(i);
            let years = |t: &Timing, phase| {
                body_years(
                    t,
                    phase,
                    rng.unit("age"),
                    rng.unit("span"),
                    rng.unit("rest"),
                )
            };
            let (age, span) = years(&h, Phase::Immature);
            assert!((0.0..7.0).contains(&age) && span > age && span >= 45.0);
            let (age, span) = years(&h, Phase::Adult);
            assert!((20.0..=50.0).contains(&age) && span > age);
            // Each phase draws an age of that phase, with life left.
            for phase in [Phase::Immature, Phase::Adolescent, Phase::Adult] {
                for t in [&h, &x] {
                    let (age, span) = years(t, phase);
                    assert!(
                        t.phase(age) == phase && span > age,
                        "{phase:?} {age} {span}"
                    );
                }
            }
        }
        // Fixed values: 0.5 * 7 and 45 + 45 * 0.5; the rest rule wins for an old body with a short span.
        assert_eq!(body_years(&h, Phase::Immature, 0.5, 0.5, 0.0), (3.5, 67.5));
        assert_eq!(body_years(&h, Phase::Adult, 1.0, 0.0, 0.5), (50.0, 61.0));
    }

    #[test]
    fn contract_drafts() {
        let t = Timing::of(&human());
        let of = |age, sex_index| body_draft(SpeciesId(7), &t, age, 70.0, sex_index);
        assert_eq!(
            of(25.0, 1),
            BodyDraft {
                species_id: SpeciesId(7),
                age_years: 25.0,
                span_years: 70.0,
                sex: Sex::Male,
                stage: LifeStage::Adult,
                phase: 2
            }
        );
        let stages = [2.0, 3.0, 12.0, 18.0, 55.0].map(|age| (of(age, 0).stage, of(age, 0).phase));
        let want = [
            (LifeStage::Infant, 0),
            (LifeStage::Child, 0),
            (LifeStage::Youth, 1),
            (LifeStage::Adult, 2),
            (LifeStage::Elder, 2),
        ];
        assert_eq!(stages, want);
        // The contract knows two sexes: the species' sex list folds by parity.
        assert_eq!(
            [0, 1, 2, 3].map(|k| of(25.0, k).sex),
            [Sex::Female, Sex::Male, Sex::Female, Sex::Male]
        );
    }
}
