//! Body generation (s06 3.1, body_gen.py / profile.py) and growth along the percentile (\[NEW\] 8.10).

use crate::params::BodyParams;
use crate::types::{sex_k, IllnessId, Sex};
use crate::util::{clamp, normal, unit};
use serde::{Deserialize, Serialize};
use we_checks::body_ref::{make_body, Body, BodyAttr, BodyOverrides, MAX_AGE_Y};
use we_checks::error::CheckError;
use we_core::id::{PersonId, WorldSeed};
use we_core::math;
use we_core::scale::BodyPart;

/// Within-population height SD (~7 cm at 171; NCD-RisC 2016).
pub const HEIGHT_SD_FRAC: f64 = 0.041;
/// BMI SD ~3.5 at 22 (Penman & Johnson 2006, Obesity 14:1155).
pub const BMI_SD_FRAC: f64 = 3.5 / 22.0;
/// Half of the M-F height difference (6.5 cm at 171; NCD-RisC 2016).
pub const SEX_HALF_FRAC: f64 = 0.038;
/// Between-population SD of mean height (NCD-RisC 2016). // [unverified]
pub const POP_HEIGHT_SD_FRAC: f64 = 0.032;
/// Between-population SD of the half-gap, share of it. // [unverified]
pub const SEX_HALF_SD_FRAC: f64 = 0.09;
/// Heritability of height (Silventoinen et al. 2003, Twin Res 6:399).
pub const H2_HEIGHT: f64 = 0.8;
/// Heritability of BMI (Elks et al. 2012, Front Endocrinol 3:29). // [unverified] midpoint
pub const H2_BMI: f64 = 0.6;
/// Polity food stock in months: neutral and maximum.
pub const FOOD_NEUTRAL: f64 = 4.0;
pub const FOOD_MAX: f64 = 9.0;
/// Height lost at food stock 0. // [unverified]
pub const STUNT_MAX: f64 = 0.06;
/// BMI multiplier at stock 0 (toward 18.5; James, Ferro-Luzzi, Waterlow 1988).
pub const BMI_HUNGER_K: f64 = 0.85;
/// BMI gain per month of plenty above neutral. // [unverified]
pub const BMI_PLENTY_PER_MONTH: f64 = 0.02;
/// Bergmann BMI slope, kg/m2 per C (Katzmarzyk & Leonard 1998, Am J Phys Anthropol 106:483). // [unverified]
pub const BERGMANN_BMI_PER_C: f64 = -0.07;
pub const T_REF_C: f64 = 15.0;

/// Occupation (OCCUPATION_MET, Compendium 2011 occupation section; codes unverified).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Occupation {
    Scribe,
    Scholar,
    Official,
    Trader,
    Healer,
    Artisan,
    Cook,
    Fisher,
    Sailor,
    Peasant,
    Hunter,
    Carpenter,
    Smith,
    Soldier,
    Warrior,
    Loader,
    Lumberjack,
    Porter,
    Apprentice,
    Child,
    None,
}

impl Occupation {
    /// Mean working MET. // [unverified] codes
    pub fn met(self) -> f64 {
        use Occupation::*;
        match self {
            Scribe | Scholar | Official => 1.5,
            Trader => 2.3,
            Healer | Cook => 2.5,
            Artisan | Child => 3.0,
            Fisher | Sailor | Carpenter => 4.0,
            Peasant => 4.5,
            Hunter | Soldier => 5.0,
            Smith | Warrior => 5.5,
            Loader | Porter => 6.5,
            Lumberjack => 6.0,
            Apprentice => 2.0,
            None => 1.8,
        }
    }
    /// Occupations at risk of old wounds.
    pub fn risky(self) -> bool {
        matches!(
            self,
            Occupation::Soldier | Occupation::Warrior | Occupation::Hunter | Occupation::Lumberjack
        )
    }
    pub fn water_trade(self) -> bool {
        matches!(self, Occupation::Fisher | Occupation::Sailor)
    }
}

/// Population parameters per polity / origin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PopulationParams {
    pub height_k: f64,
    pub sex_half_frac: f64,
    pub height_sd_frac: f64,
    pub bmi_k: f64,
    pub bmi_shift: f64,
    pub bmi_sd_frac: f64,
    /// \[NEW\] Mass of an adult of the species over a human's; 1 = human. The same build at another size: lengths go with
    /// its cube root.
    pub mass_k: f64,
    /// \[NEW\] How much warmer than a human the species lives, C; 0 = human. The heat model reads air and water less this
    /// at the warm end of what the species lives in, and less `shift_at` elsewhere.
    pub heat_shift_c: f64,
    /// \[NEW\] The two ends of what the species lives in; None = the shift is the same in every air.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heat_ends: Option<HeatEnds>,
    /// \[NEW\] What the fur of the species keeps off, clo; 0 = a bare skin.
    #[serde(default)]
    pub coat_clo: f64,
    /// \[NEW\] Partial pressure of oxygen in the air the species is made for, hPa; None = not known, thin air then does
    /// nothing to it.
    #[serde(default)]
    pub o2_home_hpa: Option<f64>,
}

/// \[NEW\] Partial pressure of oxygen a human body is made for, hPa.
pub const O2_HOME_HPA: f64 = 212.0;

/// \[NEW\] Between which airs the warmth of its home counts for a species. In the cold a body has nothing but its own
/// heat, flesh, fat and fur (`Reserves::shell`), so at the cold end the shift is none.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeatEnds {
    /// The air from which on a bare body loses more than it makes at rest, C, and the shift there.
    pub cold_c: f64,
    pub cold_shift_c: f64,
    /// The warmest, C; it lies `PopulationParams::heat_shift_c` above a human's.
    pub warm_c: f64,
}

impl PopulationParams {
    /// How much warmer than a human's an air (or water) of so many degrees must be to feel the same to the species, C:
    /// between the two ends of its range by the share of the way, beyond them as at the end. None = as at the warm end.
    pub fn shift_at(&self, medium_c: Option<f64>) -> f64 {
        let warm = self.heat_shift_c;
        match (self.heat_ends, medium_c) {
            (Some(e), Some(t)) if e.warm_c > e.cold_c => {
                let share = clamp((t - e.cold_c) / (e.warm_c - e.cold_c), 0.0, 1.0);
                e.cold_shift_c + (warm - e.cold_shift_c) * share
            }
            _ => warm,
        }
    }

    /// The air that feels to the species as `human_c` feels to a human, C: the inverse of `shift_at`.
    pub fn real_c(&self, human_c: f64) -> f64 {
        let warm = self.heat_shift_c;
        let Some(e) = self.heat_ends.filter(|e| e.warm_c > e.cold_c) else {
            return human_c + warm;
        };
        let (low, high) = (e.cold_c - e.cold_shift_c, e.warm_c - warm);
        if human_c <= low || high <= low {
            human_c + e.cold_shift_c
        } else if human_c >= high {
            human_c + warm
        } else {
            e.cold_c + (e.warm_c - e.cold_c) * (human_c - low) / (high - low)
        }
    }
}

impl Default for PopulationParams {
    fn default() -> Self {
        PopulationParams {
            height_k: 1.0,
            sex_half_frac: SEX_HALF_FRAC,
            height_sd_frac: HEIGHT_SD_FRAC,
            bmi_k: 1.0,
            bmi_shift: 0.0,
            bmi_sd_frac: BMI_SD_FRAC,
            mass_k: 1.0,
            heat_shift_c: 0.0,
            heat_ends: None,
            coat_clo: 0.0,
            o2_home_hpa: Some(O2_HOME_HPA),
        }
    }
}

/// population(seed, key, food_months?, t_mean_c?) of s06 3.1.
pub fn population_params(
    seed: WorldSeed,
    key: &str,
    food_months: Option<f64>,
    t_mean_c: Option<f64>,
) -> PopulationParams {
    let tag = ("pop", key);
    let (stunt, bmi_food) = match food_months {
        None => (1.0, 1.0),
        Some(f) => {
            let f = clamp(f, 0.0, FOOD_MAX);
            if f < FOOD_NEUTRAL {
                let lack = (FOOD_NEUTRAL - f) / FOOD_NEUTRAL;
                (1.0 - STUNT_MAX * lack, 1.0 - (1.0 - BMI_HUNGER_K) * lack)
            } else {
                (1.0, 1.0 + BMI_PLENTY_PER_MONTH * (f - FOOD_NEUTRAL))
            }
        }
    };
    PopulationParams {
        height_k: (1.0 + POP_HEIGHT_SD_FRAC * normal(seed, tag, "height")) * stunt,
        sex_half_frac: SEX_HALF_FRAC
            * (1.0 + SEX_HALF_SD_FRAC * normal(seed, tag, "dimorph")).max(0.0),
        height_sd_frac: HEIGHT_SD_FRAC,
        bmi_k: bmi_food,
        bmi_shift: t_mean_c.map_or(0.0, |t| BERGMANN_BMI_PER_C * (t - T_REF_C)),
        bmi_sd_frac: BMI_SD_FRAC,
        mass_k: 1.0,
        heat_shift_c: 0.0,
        heat_ends: None,
        coat_clo: 0.0,
        o2_home_hpa: Some(O2_HOME_HPA),
    }
}

/// inherit_z: no parents -> own; else mid = (z1 + z2)/2 (one parent: the other counts 0);
/// z = h2 mid + sqrt(max(0, 1 - h2^2/2)) own.
pub fn inherit_z(own_z: f64, parent_zs: &[f64], h2: f64) -> f64 {
    if parent_zs.is_empty() {
        return own_z;
    }
    let a = parent_zs[0];
    let b = parent_zs.get(1).copied().unwrap_or(0.0);
    let mid = (a + b) / 2.0;
    h2 * mid + (1.0 - h2 * h2 / 2.0).max(0.0).sqrt() * own_z
}

/// A scar (descriptive in Python; \[NEW\] it lowers that part's cold tolerance and agility slightly via
/// 'old_wound_factor').
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OldWound {
    pub part: BodyPart,
    /// 1..=2.
    pub severity: u8,
}

/// \[NEW\] capacity factor of an old wound on its part: 0.99 (severity 1) or 0.97 (severity 2). // [unverified]
pub fn old_wound_factor(sev: u8) -> f64 {
    if sev >= 2 {
        0.97
    } else {
        0.99
    }
}

/// \[NEW\] 8.10 age at which growth ends, years: from it `BodyProfile::grow` keeps the height and
/// `Body::grow_to` no longer adds growth tissue to the reserves.
pub const GROWTH_END_Y: f64 = 20.0;

/// Generated once per person (deterministic from seed, pid).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyProfile {
    pub pid: PersonId,
    /// Body age in human years: the age of a human of the same maturity.
    pub age: f64,
    pub sex: Option<Sex>,
    pub cm: f64,
    pub kg: f64,
    /// -1..=1.
    pub fitness: f64,
    /// 0.03..=0.6.
    pub fat_frac: f64,
    /// Swim skill 0..=100.
    pub swim: f64,
    /// 0..=1.
    pub apnea_trained: f64,
    pub immunity: Vec<IllnessId>,
    pub old_wounds: Vec<OldWound>,
    /// 0..=1.
    pub sight: f64,
    pub hearing_db: f64,
    pub hearing: f64,
    pub occupation: Option<Occupation>,
    /// \[NEW\] 8.10 the person's percentile z-scores, kept so growth follows the percentile.
    pub z_cm: f64,
    pub z_bmi: f64,
    pub z_fit: f64,
    /// The population parameters used (needed to regrow).
    pub pop: PopulationParams,
    /// \[NEW\] Speed of the species as a share of the human one (1 = human).
    pub pace: f64,
}

/// \[NEW\] What sets the eyes and ears of one person apart from the average of his age.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OwnSenses {
    /// Sharpness of the eyes over the average of the age (1 = average).
    pub acuity: f64,
    /// Hearing loss beyond that of the age, dB (>= 0).
    pub hearing_loss_db: f64,
}

/// Deurenberg, Weststrate, Seidell 1991 (Br J Nutr 65:105): fat share from BMI, age and sex.
pub fn deurenberg_fat(bmi: f64, age: f64, sex: Option<Sex>) -> f64 {
    let s = match sex {
        Some(Sex::Male) => 1.0,
        Some(Sex::Female) => 0.0,
        None => 0.5,
    };
    let pct = if age >= 16.0 {
        1.2 * bmi + 0.23 * age - 10.8 * s - 5.4
    } else {
        1.51 * bmi - 0.70 * age - 3.6 * s + 1.4
    };
    clamp(pct / 100.0, 0.03, 0.6)
}

/// \[NEW\] What the growth of a profile reads of the median body of an age (`Body::reference`), without the rest of it.
struct Median {
    height_m: f64,
    mass_kg: f64,
    vision: f64,
    hearing_db: f64,
}

impl Median {
    fn at(age: f64) -> Median {
        let of = |a: BodyAttr| a.of_body(age, 0.0);
        Median {
            height_m: of(BodyAttr::HeightM),
            mass_kg: of(BodyAttr::MassKg),
            vision: of(BodyAttr::Vision),
            hearing_db: of(BodyAttr::HearingDb),
        }
    }
}

/// Anthropometry of an age along fixed z-scores.
fn anthropometry(
    age: f64,
    sex: Option<Sex>,
    pop: &PopulationParams,
    z_cm: f64,
    z_bmi: f64,
) -> Result<(f64, f64), CheckError> {
    let base = Median::at(clamp(age, 0.0, MAX_AGE_Y));
    Ok(build_of(&base, age, sex, pop, z_cm, z_bmi))
}

/// \[NEW\] The mean child of a population at its birth: its mass, kg, and the share of fat in it.
pub fn newborn(pop: &PopulationParams) -> Result<(f64, f64), CheckError> {
    let (cm, kg) = anthropometry(0.0, None, pop, 0.0, 0.0)?;
    let bmi = kg / (cm / 100.0 * cm / 100.0) / math::cbrt(pop.mass_k);
    Ok((kg, deurenberg_fat(bmi, 0.0, None)))
}

/// Stature (cm) and mass (kg) of an age along fixed z-scores, from the reference body `base` of that age (shared by
/// make_profile and grow).
fn build_of(
    base: &Median,
    age: f64,
    sex: Option<Sex>,
    pop: &PopulationParams,
    z_cm: f64,
    z_bmi: f64,
) -> (f64, f64) {
    let adult_k = clamp((age - 11.0) / 7.0, 0.0, 1.0);
    let h_sex = base.height_m * pop.height_k * (1.0 + pop.sex_half_frac * adult_k * sex_k(sex));
    let cm = h_sex * 100.0 * (1.0 + pop.height_sd_frac * z_cm);
    let bmi_ref = base.mass_kg / (base.height_m * base.height_m) * pop.bmi_k + pop.bmi_shift;
    // Small children differ half as much in build as the grown (WHO growth standards 2006: the spread of the BMI is 8 to 9 % of
    // its median to five years, 16 % in the grown).
    let spread = pop.bmi_sd_frac * (0.5 + 0.5 * clamp((age - 5.0) / 13.0, 0.0, 1.0));
    let bmi = (bmi_ref * (1.0 + spread * z_bmi)).max(11.0);
    // the build of a human at the size of the species
    let kg = bmi * (cm / 100.0) * (cm / 100.0) * pop.mass_k;
    (cm * math::cbrt(pop.mass_k), kg)
}

/// make_profile(seed, pid, age, sex, occupation, near_water, population, parents) of s06 3.1.
/// No rounding inside the model (7.21).
#[allow(clippy::too_many_arguments)]
pub fn make_profile(
    seed: WorldSeed,
    pid: PersonId,
    age: f64,
    sex: Option<Sex>,
    occupation: Option<Occupation>,
    near_water: bool,
    pop: &PopulationParams,
    parents: &[PersonId],
    params: &BodyParams,
) -> Result<BodyProfile, CheckError> {
    let age = clamp(age, 0.0, MAX_AGE_Y);
    let base = make_body(age, 0.0, &[], &BodyOverrides::new())?;
    let pz_cm: Vec<f64> = parents
        .iter()
        .take(2)
        .map(|p| normal(seed, *p, "cm"))
        .collect();
    let pz_bmi: Vec<f64> = parents
        .iter()
        .take(2)
        .map(|p| normal(seed, *p, "bmi"))
        .collect();
    let z_cm = inherit_z(normal(seed, pid, "cm"), &pz_cm, H2_HEIGHT);
    let z_bmi = inherit_z(normal(seed, pid, "bmi"), &pz_bmi, H2_BMI);
    let (cm, kg) = anthropometry(age, sex, pop, z_cm, z_bmi)?;
    let bmi = kg / (cm / 100.0 * cm / 100.0) / math::cbrt(pop.mass_k);
    let occ = occupation.unwrap_or(Occupation::None);
    let (m0, mdiv, noise) = params.cfg.fit_from_met;
    let z_fit = normal(seed, pid, "fit");
    let fitness = clamp((occ.met() - m0) / mdiv + noise * z_fit, -1.0, 1.0);
    let fat_frac = deurenberg_fat(bmi, age, sex);
    let sight = clamp(
        base.vision * (1.0 + 0.08 * normal(seed, pid, "sight")),
        0.0,
        1.0,
    );
    let hearing_db = (base.hearing_db + 5.0 * normal(seed, pid, "hear").abs()).max(0.0);
    let hearing = clamp(1.0 - hearing_db / 100.0, 0.0, 1.0);
    // Swim skill (owner body.swim_odds).
    let odds = &params.cfg.swim_odds;
    let p = match occ {
        Occupation::Fisher => odds.fisher,
        Occupation::Sailor => odds.sailor,
        _ if near_water => odds.near_water,
        _ => odds.far,
    };
    let swim = if unit(seed, pid, "swim") >= p {
        0.0
    } else {
        let level = if occ.water_trade() {
            3
        } else {
            1 + (unit(seed, pid, "swim_level") * 3.0).floor() as usize
        };
        f64::from(params.cfg.skill_of_level(level.min(3)))
    };
    // Old wounds (owner body.old_wound_rate).
    let rate = if occ.risky() {
        params.cfg.old_wound_rate.risk
    } else {
        params.cfg.old_wound_rate.normal
    } * (age - 16.0).max(0.0)
        / 10.0;
    let mut left = rate;
    let mut old_wounds = Vec::new();
    let parts = [
        BodyPart::LeftArm,
        BodyPart::RightArm,
        BodyPart::LeftLeg,
        BodyPart::RightLeg,
        BodyPart::Chest,
        BodyPart::Head,
    ];
    for n in 0..6 {
        if left <= 0.0 {
            break;
        }
        if unit(seed, pid, &format!("wound{n}")) < left.min(1.0) {
            let part =
                parts[((unit(seed, pid, &format!("wound_part{n}")) * 6.0).floor() as usize).min(5)];
            let severity =
                1 + ((unit(seed, pid, &format!("wound_sev{n}")) * 2.0).floor() as u8).min(1);
            old_wounds.push(OldWound { part, severity });
        }
        left -= 1.0;
    }
    Ok(BodyProfile {
        pid,
        age,
        sex,
        cm,
        kg,
        fitness,
        fat_frac,
        swim,
        apnea_trained: 0.0,
        immunity: Vec::new(),
        old_wounds,
        sight,
        hearing_db,
        hearing,
        occupation,
        z_cm,
        z_bmi,
        z_fit,
        pop: pop.clone(),
        pace: 1.0,
    })
}

impl BodyProfile {
    /// The physical body of the profile: make_body(age, fitness) with the generated height, mass,
    /// sight and hearing as overrides, and the profile's immunity. The grip of another species goes with its mass to the
    /// power 2/3 (the cross-section of the muscle).
    pub fn phys(&self) -> Result<Body, CheckError> {
        let mut ov = BodyOverrides::new();
        ov.insert(BodyAttr::HeightM, self.cm / 100.0);
        ov.insert(BodyAttr::MassKg, self.kg);
        ov.insert(BodyAttr::Vision, self.sight);
        ov.insert(BodyAttr::HearingDb, self.hearing_db);
        let mut b = make_body(self.age, self.fitness, &self.immunity, &ov)?;
        if self.pop.mass_k != 1.0 {
            b.grip_kg *= math::powf(self.pop.mass_k, 2.0 / 3.0);
        }
        Ok(b)
    }
    /// BMI, kg/m2.
    pub fn bmi(&self) -> f64 {
        self.kg / (self.cm / 100.0 * self.cm / 100.0)
    }
    /// \[NEW\] BMI of the same build at human size, kg/m2: what the human formulas of body fat read.
    pub fn human_bmi(&self) -> f64 {
        self.bmi() / math::cbrt(self.pop.mass_k)
    }
    /// \[NEW\] What sets these eyes and ears apart from the average of the age. The age itself is in the tables of the
    /// senses.
    pub fn own_senses(&self) -> Result<OwnSenses, CheckError> {
        let base = make_body(
            clamp(self.age, 0.0, MAX_AGE_Y),
            0.0,
            &[],
            &BodyOverrides::new(),
        )?;
        Ok(OwnSenses {
            acuity: if base.vision > 0.0 {
                self.sight / base.vision
            } else {
                0.0
            },
            hearing_loss_db: (self.hearing_db - base.hearing_db).max(0.0),
        })
    }
    /// \[NEW\] 8.10 growth and ageing: the profile at a new age along the same percentiles (height z,
    /// BMI z, fitness noise). Adults (>= `GROWTH_END_Y`) keep their height; mass follows the BMI curve.
    pub fn grow(&self, new_age: f64) -> Result<BodyProfile, CheckError> {
        let new_age = clamp(new_age, 0.0, MAX_AGE_Y);
        // An age out of the tables is refused, as `make_body` does.
        if !(0.0..=MAX_AGE_Y).contains(&self.age) {
            Body::reference(self.age)?;
        }
        let (base, base_old) = (Median::at(new_age), Median::at(self.age));
        let build = |b, age| build_of(b, age, self.sex, &self.pop, self.z_cm, self.z_bmi);
        let (cm_new, kg_new) = build(&base, new_age);
        let (cm_old, kg_old) = build(&base_old, self.age);
        let mut out = self.clone();
        out.age = new_age;
        // Keep any individual deviation (starvation, overrides) as a ratio to the curve.
        out.cm = if self.age >= GROWTH_END_Y && new_age >= GROWTH_END_Y {
            self.cm
        } else {
            self.cm * cm_new / cm_old.max(1e-9)
        };
        out.kg = self.kg * kg_new / kg_old.max(1e-9);
        out.fat_frac = deurenberg_fat(out.human_bmi(), new_age, self.sex);
        out.sight = clamp(
            self.sight * base.vision / base_old.vision.max(1e-9),
            0.0,
            1.0,
        );
        out.hearing_db = (self.hearing_db + base.hearing_db - base_old.hearing_db).max(0.0);
        out.hearing = clamp(1.0 - out.hearing_db / 100.0, 0.0, 1.0);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_median_of_growth_is_that_of_the_reference_body() {
        for i in 0..=2400 {
            let age = f64::from(i) * 0.05;
            let (m, b) = (Median::at(age), Body::reference(age).unwrap());
            assert_eq!(
                (m.height_m, m.mass_kg, m.vision, m.hearing_db),
                (b.height_m, b.mass_kg, b.vision, b.hearing_db)
            );
        }
    }

    fn prof(seed: u64, pid: u64, parents: &[PersonId]) -> BodyProfile {
        make_profile(
            WorldSeed(seed),
            PersonId(pid),
            30.0,
            Some(Sex::Male),
            Some(Occupation::Peasant),
            true,
            &PopulationParams::default(),
            parents,
            &BodyParams::default(),
        )
        .unwrap()
    }

    #[test]
    fn deterministic_profile() {
        assert_eq!(prof(1, 5, &[]), prof(1, 5, &[]));
        assert_ne!(prof(1, 5, &[]), prof(1, 6, &[]));
        let p = prof(1, 5, &[]);
        assert!(p.cm > 140.0 && p.cm < 210.0);
        assert!((-1.0..=1.0).contains(&p.fitness));
        assert!((0.03..=0.6).contains(&p.fat_frac));
        assert!(p.phys().is_ok());
    }

    #[test]
    fn inherit_regresses() {
        assert_eq!(inherit_z(1.0, &[], 0.8), 1.0);
        let z = inherit_z(0.0, &[2.0, 2.0], 0.8);
        assert!((z - 1.6).abs() < 1e-12);
        // one parent: the other counts 0
        assert!((inherit_z(0.0, &[2.0], 0.8) - 0.8).abs() < 1e-12);
    }

    #[test]
    fn tall_parents_regress_toward_mean() {
        // Statistically over many children of parents with z ~ +2, mean child z = 0.8 * 2 = 1.6.
        let mut sum = 0.0;
        let n = 400;
        for i in 0..n {
            sum += inherit_z(
                normal(WorldSeed(3), PersonId(i), "cm"),
                &[2.0, 2.0],
                H2_HEIGHT,
            );
        }
        let mean = sum / f64::from(n as u32);
        assert!((mean - 1.6).abs() < 0.15, "{mean}");
    }

    #[test]
    fn population_effects() {
        let s = WorldSeed(9);
        let hungry = population_params(s, "a", Some(0.0), None);
        let normal_ = population_params(s, "a", Some(4.0), None);
        assert!(hungry.height_k < normal_.height_k);
        assert!((hungry.bmi_k - 0.85).abs() < 1e-12);
        let cold = population_params(s, "a", None, Some(-5.0));
        assert!((cold.bmi_shift - 1.4).abs() < 1e-12);
    }

    #[test]
    fn deurenberg() {
        let f = deurenberg_fat(22.0, 30.0, Some(Sex::Male));
        assert!((f - (1.2 * 22.0 + 0.23 * 30.0 - 10.8 - 5.4) / 100.0).abs() < 1e-12);
        assert_eq!(deurenberg_fat(5.0, 30.0, Some(Sex::Male)), 0.03);
    }

    #[test]
    fn a_small_species_is_a_human_build_at_its_size() {
        let mass_k = 5.0 / 70.0;
        let of = |pop: &PopulationParams| {
            make_profile(
                WorldSeed(1),
                PersonId(5),
                30.0,
                Some(Sex::Male),
                Some(Occupation::Peasant),
                true,
                pop,
                &[],
                &BodyParams::default(),
            )
            .unwrap()
        };
        let (man, small) = (
            of(&PopulationParams::default()),
            of(&PopulationParams {
                mass_k,
                ..PopulationParams::default()
            }),
        );
        let l = math::cbrt(mass_k);
        assert!(
            (small.cm / man.cm - l).abs() < 1e-12 && (small.kg / man.kg - mass_k).abs() < 1e-12
        );
        assert!(
            (small.human_bmi() - man.bmi()).abs() < 1e-9
                && (small.fat_frac - man.fat_frac).abs() < 1e-9
        );
        assert_eq!(man.human_bmi(), man.bmi());
        // 175 cm and 70 kg become 72.6 cm and 5.0 kg of the same build
        let by_hand = BodyProfile {
            cm: 175.0 * l,
            kg: 70.0 * mass_k,
            ..small.clone()
        };
        assert!(
            (by_hand.cm - 72.6).abs() < 0.05
                && (by_hand.kg - 5.0).abs() < 1e-9
                && (by_hand.human_bmi() - 22.86).abs() < 0.01
        );
        // the grip follows the cross-section of the muscle
        let grip = small.phys().unwrap().grip_kg
            / BodyProfile {
                pop: PopulationParams::default(),
                ..small.clone()
            }
            .phys()
            .unwrap()
            .grip_kg;
        assert!((grip - 0.17215).abs() < 1e-4, "{grip}");
        // it grows along the same curve
        let (big, little) = (man.grow(45.0).unwrap(), small.grow(45.0).unwrap());
        assert!(
            (little.kg / big.kg - mass_k).abs() < 1e-9
                && (little.fat_frac - big.fat_frac).abs() < 1e-9
        );
    }

    #[test]
    fn own_senses_leave_the_age_out() {
        let base = make_body(30.0, 0.0, &[], &BodyOverrides::new()).unwrap();
        let p = BodyProfile {
            sight: 0.84 * base.vision,
            hearing_db: base.hearing_db + 5.0,
            ..prof(1, 5, &[])
        };
        let own = p.own_senses().unwrap();
        assert!(
            (own.acuity - 0.84).abs() < 1e-12 && (own.hearing_loss_db - 5.0).abs() < 1e-12,
            "{own:?}"
        );
        let average = BodyProfile {
            sight: base.vision,
            hearing_db: 0.0,
            ..p
        };
        assert_eq!(
            average.own_senses().unwrap(),
            OwnSenses {
                acuity: 1.0,
                hearing_loss_db: 0.0
            }
        );
    }

    #[test]
    fn growth_keeps_percentile() {
        let kid = make_profile(
            WorldSeed(2),
            PersonId(11),
            6.0,
            Some(Sex::Female),
            None,
            false,
            &PopulationParams::default(),
            &[],
            &BodyParams::default(),
        )
        .unwrap();
        let grown = kid.grow(20.0).unwrap();
        let direct = make_profile(
            WorldSeed(2),
            PersonId(11),
            20.0,
            Some(Sex::Female),
            None,
            false,
            &PopulationParams::default(),
            &[],
            &BodyParams::default(),
        )
        .unwrap();
        assert!(
            (grown.cm - direct.cm).abs() < 1e-6,
            "{} vs {}",
            grown.cm,
            direct.cm
        );
        assert!(grown.cm > kid.cm);
    }
}
