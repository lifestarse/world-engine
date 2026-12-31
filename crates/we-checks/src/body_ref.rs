//! Reference body tables by age (p6 3.4): "population medians, sexes averaged; plausible, not clinical".
//!
//! we-checks owns these tables (ARCHITECTURE.md 12 #7, DECISIONS 6); we-body builds its living body on
//! them. Piecewise-linear interpolation, flat outside the ends. Also the anthropometry of s09 3.0
//! (ARCHITECTURE.md C3): shoulder width, body radius, chest depth, step length, arm reach.

use crate::error::{finite, CheckError};
use crate::ids::DiseaseId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::error::{InvalidInput, InvalidReason};
use we_core::math;
use we_core::scale::BodyPart;

/// Standard gravity, m/s^2: turns forces measured in kgf (the grip) into newtons. A reference of the unit, not the
/// gravity of the place: weights take that as an argument.
pub const G: f64 = 9.80665;
/// Hand-grip strength of the reference adult, kgf (capacity strength = 1).
pub const REF_GRIP_KG: f64 = 41.0;
/// Sprint speed of the reference adult, m/s (capacity speed = 1).
pub const REF_SPRINT_M_S: f64 = 7.5;
/// Simple visual reaction time of the reference adult, ms (capacity reaction = 1).
pub const REF_REACTION_MS: f64 = 240.0;
/// Age of the reference adult: the sprint node equal to `REF_SPRINT_M_S`; grip and reaction are the
/// references at the same node.
pub const REF_AGE_Y: f64 = 20.0;
/// Reference body mass of the size scaling in combat and force, kg.
pub const REF_MASS_KG: f64 = 70.0;
/// Accepted age range of `make_body`, years.
pub const MAX_AGE_Y: f64 = 120.0;

/// Attributes of a body that have an age table.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyAttr {
    HeightM,
    MassKg,
    GripKg,
    SprintMS,
    ReactionMs,
    FineMotor,
    Agility,
    Endurance,
    Speech,
    Cognition,
    Vision,
    HearingDb,
}

/// (age years, value) nodes.
pub type AgeTable = &'static [(f64, f64)];

const HEIGHT_M: AgeTable = &[
    (0.0, 0.50),
    (1.0, 0.75),
    (2.0, 0.87),
    (3.0, 0.96),
    (5.0, 1.10),
    (7.0, 1.22),
    (10.0, 1.38),
    (13.0, 1.56),
    (16.0, 1.68),
    (20.0, 1.71),
    (60.0, 1.70),
    (90.0, 1.66),
];
const MASS_KG: AgeTable = &[
    (0.0, 3.3),
    (0.5, 7.6),
    (1.0, 9.6),
    (2.0, 12.2),
    (3.0, 14.3),
    (5.0, 18.3),
    (7.0, 23.0),
    (10.0, 32.0),
    (13.0, 46.0),
    (16.0, 58.0),
    (20.0, 65.0),
    (50.0, 70.0),
    (90.0, 62.0),
];
const GRIP_KG: AgeTable = &[
    (0.0, 0.2),
    (1.0, 1.5),
    (3.0, 4.0),
    (5.0, 7.0),
    (7.0, 11.0),
    (10.0, 18.0),
    (13.0, 27.0),
    (16.0, 35.0),
    (20.0, 41.0),
    (35.0, 42.0),
    (50.0, 38.0),
    (60.0, 34.0),
    (70.0, 29.0),
    (80.0, 23.0),
    (90.0, 18.0),
];
const SPRINT_M_S: AgeTable = &[
    (0.0, 0.0),
    (0.7, 0.15),
    (1.0, 0.5),
    (2.0, 1.5),
    (3.0, 2.5),
    (5.0, 3.8),
    (7.0, 4.8),
    (10.0, 5.8),
    (13.0, 6.6),
    (16.0, 7.2),
    (20.0, 7.5),
    (30.0, 7.3),
    (50.0, 6.0),
    (70.0, 3.8),
    (90.0, 1.5),
];
const REACTION_MS: AgeTable = &[
    (0.0, 1500.0),
    (1.0, 800.0),
    (3.0, 620.0),
    (5.0, 480.0),
    (7.0, 400.0),
    (10.0, 330.0),
    (13.0, 280.0),
    (16.0, 250.0),
    (20.0, 240.0),
    (30.0, 245.0),
    (50.0, 270.0),
    (70.0, 320.0),
    (90.0, 420.0),
];
const FINE_MOTOR: AgeTable = &[
    (0.0, 0.01),
    (0.5, 0.06),
    (1.0, 0.15),
    (2.0, 0.25),
    (3.0, 0.35),
    (5.0, 0.55),
    (7.0, 0.7),
    (10.0, 0.85),
    (14.0, 0.97),
    (20.0, 1.0),
    (50.0, 0.97),
    (70.0, 0.85),
    (90.0, 0.6),
];
const AGILITY: AgeTable = &[
    (0.0, 0.0),
    (1.0, 0.1),
    (2.0, 0.3),
    (3.0, 0.45),
    (5.0, 0.65),
    (7.0, 0.78),
    (10.0, 0.9),
    (14.0, 1.0),
    (30.0, 1.0),
    (60.0, 0.85),
    (75.0, 0.65),
    (90.0, 0.4),
];
const ENDURANCE: AgeTable = &[
    (0.0, 0.05),
    (1.0, 0.15),
    (3.0, 0.3),
    (5.0, 0.45),
    (8.0, 0.65),
    (12.0, 0.85),
    (16.0, 1.0),
    (30.0, 1.0),
    (50.0, 0.85),
    (70.0, 0.6),
    (90.0, 0.35),
];
const SPEECH: AgeTable = &[
    (0.0, 0.0),
    (1.0, 0.05),
    (2.0, 0.3),
    (3.0, 0.55),
    (5.0, 0.85),
    (7.0, 0.95),
    (10.0, 1.0),
    (90.0, 0.95),
];
const COGNITION: AgeTable = &[
    (0.0, 0.02),
    (1.0, 0.1),
    (3.0, 0.3),
    (5.0, 0.45),
    (7.0, 0.6),
    (10.0, 0.75),
    (14.0, 0.9),
    (20.0, 1.0),
    (60.0, 0.95),
    (80.0, 0.8),
    (90.0, 0.7),
];
const VISION: AgeTable = &[
    (0.0, 0.03),
    (0.5, 0.25),
    (1.0, 0.4),
    (3.0, 0.8),
    (6.0, 1.0),
    (40.0, 1.0),
    (60.0, 0.85),
    (80.0, 0.6),
    (90.0, 0.45),
];
const HEARING_DB: AgeTable = &[
    (0.0, 30.0),
    (1.0, 15.0),
    (5.0, 5.0),
    (20.0, 0.0),
    (50.0, 10.0),
    (70.0, 30.0),
    (90.0, 50.0),
];
/// Blood volume per body mass, ml/kg.
pub const BLOOD_ML_KG: AgeTable = &[
    (0.0, 85.0),
    (1.0, 80.0),
    (5.0, 75.0),
    (16.0, 70.0),
    (90.0, 65.0),
];
/// Head share of the body surface, percent (rule of nines, child head adjusted).
pub const HEAD_SHARE_PCT: AgeTable = &[
    (0.0, 19.0),
    (1.0, 17.0),
    (5.0, 13.0),
    (10.0, 11.0),
    (15.0, 9.0),
    (90.0, 9.0),
];

impl BodyAttr {
    pub const ALL: [BodyAttr; 12] = [
        BodyAttr::HeightM,
        BodyAttr::MassKg,
        BodyAttr::GripKg,
        BodyAttr::SprintMS,
        BodyAttr::ReactionMs,
        BodyAttr::FineMotor,
        BodyAttr::Agility,
        BodyAttr::Endurance,
        BodyAttr::Speech,
        BodyAttr::Cognition,
        BodyAttr::Vision,
        BodyAttr::HearingDb,
    ];
    /// The age table of this attribute.
    pub fn table(self) -> AgeTable {
        match self {
            BodyAttr::HeightM => HEIGHT_M,
            BodyAttr::MassKg => MASS_KG,
            BodyAttr::GripKg => GRIP_KG,
            BodyAttr::SprintMS => SPRINT_M_S,
            BodyAttr::ReactionMs => REACTION_MS,
            BodyAttr::FineMotor => FINE_MOTOR,
            BodyAttr::Agility => AGILITY,
            BodyAttr::Endurance => ENDURANCE,
            BodyAttr::Speech => SPEECH,
            BodyAttr::Cognition => COGNITION,
            BodyAttr::Vision => VISION,
            BodyAttr::HearingDb => HEARING_DB,
        }
    }
    /// Reference (median) value at an age, unrounded.
    pub fn at_age(self, age_years: f64) -> f64 {
        interp(self.table(), age_years)
    }
    /// \[NEW\] The value a body of an age and a fitness has: `at_age` rounded to 4 places, what fitness scales times
    /// (1 + 0.4 fitness) and rounded again.
    pub fn of_body(self, age_years: f64, fitness: f64) -> f64 {
        let v = math::round_to(self.at_age(age_years), 4);
        if self.fitness_scaled() {
            math::round_to(v * (1.0 + 0.4 * fitness), 4)
        } else {
            v
        }
    }
    /// Scaled by fitness (grip, sprint, endurance).
    pub fn fitness_scaled(self) -> bool {
        matches!(
            self,
            BodyAttr::GripKg | BodyAttr::SprintMS | BodyAttr::Endurance
        )
    }
}

/// Piecewise-linear interpolation over (x, y) nodes in ascending x, flat outside the ends.
pub fn interp(table: &[(f64, f64)], x: f64) -> f64 {
    let Some(&(x0, y0)) = table.first() else {
        return 0.0;
    };
    if x <= x0 {
        return y0;
    }
    for w in table.windows(2) {
        let ((a, ya), (b, yb)) = (w[0], w[1]);
        if x <= b {
            if b == a {
                return yb;
            }
            return ya + (yb - ya) * (x - a) / (b - a);
        }
    }
    table.last().map_or(0.0, |&(_, y)| y)
}

/// Body in physical units (p6 2.2). Built by `make_body` from the age tables, or by we-body from its own
/// living state; `validate` checks a body from any source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    /// 0..=120.
    pub age_years: f64,
    pub height_m: f64,
    pub mass_kg: f64,
    /// Hand-grip strength, kgf.
    pub grip_kg: f64,
    pub sprint_m_s: f64,
    /// Simple visual reaction time.
    pub reaction_ms: f64,
    /// 0..1.
    pub fine_motor: f64,
    /// 0..1.
    pub agility: f64,
    /// 0..1, fitness-scaled up to 1.4.
    pub endurance: f64,
    /// 0..1.
    pub speech: f64,
    /// 0..1.
    pub cognition: f64,
    /// 0..1 acuity: the minimum resolvable angle is 1/vision arcmin.
    pub vision: f64,
    /// Hearing threshold, dB HL (0 normal, 100 deaf).
    pub hearing_db: f64,
    /// Diseases this body is immune to. Belongs to the body (lost on a body swap).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub immunity: BTreeSet<DiseaseId>,
}

/// Overrides of table attributes at creation.
pub type BodyOverrides = BTreeMap<BodyAttr, f64>;

impl Body {
    pub fn get(&self, attr: BodyAttr) -> f64 {
        match attr {
            BodyAttr::HeightM => self.height_m,
            BodyAttr::MassKg => self.mass_kg,
            BodyAttr::GripKg => self.grip_kg,
            BodyAttr::SprintMS => self.sprint_m_s,
            BodyAttr::ReactionMs => self.reaction_ms,
            BodyAttr::FineMotor => self.fine_motor,
            BodyAttr::Agility => self.agility,
            BodyAttr::Endurance => self.endurance,
            BodyAttr::Speech => self.speech,
            BodyAttr::Cognition => self.cognition,
            BodyAttr::Vision => self.vision,
            BodyAttr::HearingDb => self.hearing_db,
        }
    }
    pub fn set(&mut self, attr: BodyAttr, v: f64) {
        let f = match attr {
            BodyAttr::HeightM => &mut self.height_m,
            BodyAttr::MassKg => &mut self.mass_kg,
            BodyAttr::GripKg => &mut self.grip_kg,
            BodyAttr::SprintMS => &mut self.sprint_m_s,
            BodyAttr::ReactionMs => &mut self.reaction_ms,
            BodyAttr::FineMotor => &mut self.fine_motor,
            BodyAttr::Agility => &mut self.agility,
            BodyAttr::Endurance => &mut self.endurance,
            BodyAttr::Speech => &mut self.speech,
            BodyAttr::Cognition => &mut self.cognition,
            BodyAttr::Vision => &mut self.vision,
            BodyAttr::HearingDb => &mut self.hearing_db,
        };
        *f = v;
    }
    /// The median body of an age (fitness 0, no immunity, no overrides).
    pub fn reference(age_years: f64) -> Result<Body, CheckError> {
        make_body(age_years, 0.0, &[], &BodyOverrides::new())
    }
    /// Every field finite; age in 0..=120; height, mass and reaction time positive; nothing negative.
    pub fn validate(&self) -> Result<(), CheckError> {
        crate::error::in_range(self.age_years, 0.0, MAX_AGE_Y, "body.age_years")?;
        for a in BodyAttr::ALL {
            let v = finite(self.get(a), "body attribute")?;
            if v < 0.0 {
                return Err(InvalidInput::new("body attribute", InvalidReason::Negative).into());
            }
        }
        for (v, f) in [
            (self.height_m, "body.height_m"),
            (self.mass_kg, "body.mass_kg"),
            (self.reaction_ms, "body.reaction_ms"),
        ] {
            if !(v > 0.0) {
                return Err(InvalidInput::new(f, InvalidReason::Other("must be > 0")).into());
            }
        }
        Ok(())
    }
}

/// p6 3.4 `make_body`: each attribute = round(interp, 4); grip, sprint, endurance times (1 + 0.4 fitness),
/// rounded to 4 again. Overrides must be finite. Age in 0..=120, fitness in -1..=1.
/// Example age 30: height 1.7075, mass 66.6667, grip 41.6667, sprint 7.3, reaction 245.
pub fn make_body(
    age_years: f64,
    fitness: f64,
    immunity: &[DiseaseId],
    overrides: &BodyOverrides,
) -> Result<Body, CheckError> {
    crate::error::in_range(age_years, 0.0, MAX_AGE_Y, "age_years")?;
    crate::error::in_range(fitness, -1.0, 1.0, "fitness")?;
    let mut b = Body {
        age_years,
        height_m: 0.0,
        mass_kg: 0.0,
        grip_kg: 0.0,
        sprint_m_s: 0.0,
        reaction_ms: 0.0,
        fine_motor: 0.0,
        agility: 0.0,
        endurance: 0.0,
        speech: 0.0,
        cognition: 0.0,
        vision: 0.0,
        hearing_db: 0.0,
        immunity: immunity.iter().copied().collect(),
    };
    for a in BodyAttr::ALL {
        b.set(a, a.of_body(age_years, fitness));
    }
    for (&a, &v) in overrides {
        b.set(a, finite(v, "body override")?);
    }
    // An override can still break the body (mass 0, negative sight): never hand out what `validate` refuses.
    b.validate()?;
    Ok(b)
}

/// Mosteller body surface area, m^2 (1.70 m / 70 kg -> 1.818).
pub fn bsa_m2(body: &Body) -> f64 {
    math::sqrt(body.height_m * 100.0 * body.mass_kg / 3600.0)
}

/// Blood volume per kg at an age, ml/kg.
pub fn blood_ml_per_kg(age_years: f64) -> f64 {
    interp(BLOOD_ML_KG, age_years)
}

/// Blood volume, litres (16 y, 70 kg -> 4.9 L).
pub fn blood_volume_l(body: &Body) -> f64 {
    body.mass_kg * blood_ml_per_kg(body.age_years) / 1000.0
}

/// Percent of body surface per part in `BodyPart::ALL` order (rule of nines, child head adjusted):
/// head from the age table, neck 1, chest 18, abdomen 18, arms 9 each, legs share the rest. Sums to 100.
pub fn hit_shares(body: &Body) -> [f64; 8] {
    let head = interp(HEAD_SHARE_PCT, body.age_years);
    let leg = (100.0 - head - 1.0 - 36.0 - 18.0) / 2.0;
    [head, 1.0, 18.0, 18.0, 9.0, 9.0, leg, leg]
}

/// Share of one part.
pub fn hit_share(body: &Body, part: BodyPart) -> f64 {
    hit_shares(body)[part as usize]
}

/// ATLS haemorrhage class 0..=4 by share of blood volume lost: < .05 -> 0, < .15 -> 1, < .30 -> 2,
/// < .40 -> 3, else 4.
pub fn shock_class(lost_l: f64, body: &Body) -> u8 {
    let vol = blood_volume_l(body);
    let share = if vol > 0.0 { lost_l / vol } else { 1.0 };
    if share < 0.05 {
        0
    } else if share < 0.15 {
        1
    } else if share < 0.30 {
        2
    } else if share < 0.40 {
        3
    } else {
        4
    }
}

/// Anthropometry (s09 3.0, moved here by ARCHITECTURE.md C3).
pub mod anthro {
    /// Median adult stature at 20 y (the height table node).
    pub const ADULT_HEIGHT_M: f64 = 1.71;
    /// Shoulder width / height (Drillis & Contini 1966, NYU TR 1166.03; Winter fig. 4.1).
    pub const SHOULDER_SHARE: f64 = 0.259;
    /// Chest depth / height (ANSUR II 2012 medians, 0.14-0.15).
    pub const CHEST_DEPTH_SHARE: f64 = 0.145;
    /// Step length / height (Hunter et al., body locomotion).
    pub const STEP_SHARE: f64 = 0.415;
    /// Reach of the bare arm (fist), m (p6 combat WEAPONS).
    pub const ARM_REACH_M: f64 = 0.7;

    pub fn shoulder_width_m(height_m: f64) -> f64 {
        SHOULDER_SHARE * height_m
    }
    /// Floor-occupancy and line-of-sight blocking circle: half the shoulder width (0.221445 m at 1.71 m).
    pub fn body_radius_m(height_m: f64) -> f64 {
        shoulder_width_m(height_m) / 2.0
    }
    pub fn chest_depth_m(height_m: f64) -> f64 {
        CHEST_DEPTH_SHARE * height_m
    }
    /// 0.70965 m at 1.71 m.
    pub fn step_m(height_m: f64) -> f64 {
        STEP_SHARE * height_m
    }
    /// Distance from centre at which a hand reaches a body: 0.7 + chest_depth/2 (0.82397 m at 1.71 m).
    pub fn catch_m(height_m: f64) -> f64 {
        ARM_REACH_M + chest_depth_m(height_m) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn age_30_body() {
        let b = Body::reference(30.0).unwrap();
        assert_eq!(b.height_m, 1.7075);
        assert_eq!(b.mass_kg, 66.6667);
        assert_eq!(b.grip_kg, 41.6667);
        assert_eq!(b.sprint_m_s, 7.3);
        assert_eq!(b.reaction_ms, 245.0);
        assert_eq!(b.fine_motor, 0.99);
        assert_eq!(b.agility, 1.0);
        assert_eq!(b.endurance, 1.0);
        assert_eq!(b.speech, 0.9875);
        assert_eq!(b.cognition, 0.9875);
        assert_eq!(b.vision, 1.0);
        assert_eq!(b.hearing_db, 3.3333);
        b.validate().unwrap();
    }

    #[test]
    fn fitness_and_overrides() {
        let fit = make_body(30.0, 1.0, &[], &BodyOverrides::new()).unwrap();
        assert_eq!(fit.sprint_m_s, 10.22);
        assert_eq!(fit.endurance, 1.4);
        let mut o = BodyOverrides::new();
        o.insert(BodyAttr::MassKg, 90.0);
        assert_eq!(make_body(30.0, 0.0, &[], &o).unwrap().mass_kg, 90.0);
        o.insert(BodyAttr::MassKg, f64::NAN);
        assert!(make_body(30.0, 0.0, &[], &o).is_err());
        assert!(make_body(121.0, 0.0, &[], &BodyOverrides::new()).is_err());
        assert!(make_body(30.0, 1.5, &[], &BodyOverrides::new()).is_err());
        assert!(make_body(f64::INFINITY, 0.0, &[], &BodyOverrides::new()).is_err());
    }

    #[test]
    fn physics_helpers() {
        // p6 6.13
        let mut b = Body::reference(30.0).unwrap();
        b.height_m = 1.70;
        b.mass_kg = 70.0;
        assert!(close(bsa_m2(&b), 1.818, 5e-4));
        let mut t = Body::reference(16.0).unwrap();
        t.mass_kg = 70.0;
        assert!(close(blood_volume_l(&t), 4.9, 1e-12));
        let baby = Body::reference(0.0).unwrap();
        let man = Body::reference(30.0).unwrap();
        let ratio = (bsa_m2(&baby) / baby.mass_kg) / (bsa_m2(&man) / man.mass_kg);
        assert!(ratio > 2.0 && ratio < 3.5, "{ratio}");
    }

    #[test]
    fn rule_of_nines() {
        // p6 6.14
        for age in [0.0, 0.5, 3.0, 8.0, 30.0, 90.0] {
            let s: f64 = hit_shares(&Body::reference(age).unwrap()).iter().sum();
            assert!(close(s, 100.0, 1e-9));
        }
        let adult = hit_shares(&Body::reference(30.0).unwrap());
        assert_eq!((adult[0], adult[4], adult[6]), (9.0, 9.0, 18.0));
        assert!(hit_shares(&Body::reference(0.0).unwrap())[0] > 18.0);
    }

    #[test]
    fn atls_classes() {
        // p6 6.15
        let b = Body::reference(30.0).unwrap();
        let v = blood_volume_l(&b);
        let classes: Vec<u8> = [0.0, 0.10, 0.2, 0.35, 0.45]
            .iter()
            .map(|s| shock_class(s * v, &b))
            .collect();
        assert_eq!(classes, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn anthropometry() {
        assert!(close(anthro::body_radius_m(1.71), 0.221445, 1e-9));
        assert!(close(anthro::step_m(1.71), 0.70965, 1e-9));
        assert!(close(anthro::catch_m(1.71), 0.823975, 1e-9));
    }

    #[test]
    fn interp_ends() {
        assert_eq!(interp(HEIGHT_M, -1.0), 0.5);
        assert_eq!(interp(HEIGHT_M, 200.0), 1.66);
        assert_eq!(interp(&[], 3.0), 0.0);
        assert!(close(interp(HEIGHT_M, 0.5), 0.625, 1e-12));
    }
}
