//! Swimming and buoyancy (s06 3.8, swim.py).

use crate::params::BodyParams;
use crate::types::{Sex, SwimMode};
use crate::util::interp;
use serde::{Deserialize, Serialize};
use we_contracts::body::{FloatAid, SubmergedMass};
use we_core::math;

/// Swimming mechanical efficiency (Toussaint et al. 1990, Eur J Appl Physiol 60:409).
pub const SWIM_EFF: f64 = 0.07;
/// Head segment share of mass (Dempster 1955).
pub const HEAD_MASS_SHARE: f64 = 0.081;
/// Default cloth density in water, kg/m3.
pub const CLOTH_DENSITY: f64 = 1500.0;
/// Fresh water density.
pub const FRESH_WATER: f64 = 1000.0;

/// Lung fill.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lungs {
    Full,
    Normal,
    Empty,
}

/// Body density at residual lung volume (Siri 1961): 495/(fat% + 450) * 1000 kg/m3.
pub fn body_density(fat_frac: f64) -> f64 {
    let f = fat_frac.clamp(0.02, 0.7);
    495.0 / (f * 100.0 + 450.0) * 1000.0
}

/// Vital capacity, L (Quanjer 1993, ECSC/ERS, Eur Respir J 6 Suppl 16); floor 0.5 L.
pub fn vital_capacity_l(height_m: f64, age: f64, sex: Option<Sex>) -> f64 {
    let a = age.max(18.0);
    let m = 6.10 * height_m - 0.028 * a - 4.65;
    let f = 4.66 * height_m - 0.024 * a - 3.28;
    let mut vc = crate::types::by_sex(sex, f, m, (m + f) / 2.0);
    if age < 18.0 {
        vc *= math::powi(height_m / 1.7, 3).min(1.0);
    }
    vc.max(0.5)
}

/// Air in the lungs, L: Full = VC; Normal = 0.25 VC + 0.25 (ERV ~ 0.25 VC, West); Empty = 0.
pub fn lung_air_l(vc: f64, lungs: Lungs) -> f64 {
    match lungs {
        Lungs::Full => vc,
        Lungs::Normal => 0.25 * vc + 0.25,
        Lungs::Empty => 0.0,
    }
}

/// Submerged weight of gear, kg: sum kg (1 - 1000/density).
pub fn gear_in_water_kg(gear: &[SubmergedMass]) -> f64 {
    gear.iter().map(|g| g.kg * (1.0 - FRESH_WATER / g.density_kg_m3.max(1.0))).sum()
}

/// Float lift per person, N.
pub fn float_share(items: &[FloatAid]) -> f64 {
    items.iter().map(|f| f.lift_n / f64::from(f.people.max(1))).sum()
}

/// Static description of a floating body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Floater {
    pub kg: f64,
    pub fat_frac: f64,
    pub height_m: f64,
    pub age: f64,
    pub sex: Option<Sex>,
}

/// buoyancy_n = ((kg/density + air/1000) rho - kg) g - gear_wet g + floats (+ floats), g of the place in m/s2.
pub fn buoyancy_n(b: &Floater, gear_wet_kg: f64, floats_n: f64, lungs: Lungs, rho_water: f64, g: f64) -> f64 {
    let dens = body_density(b.fat_frac);
    let air = lung_air_l(vital_capacity_l(b.height_m, b.age, b.sex), lungs);
    ((b.kg / dens + air / 1000.0) * rho_water - b.kg) * g - gear_wet_kg * g + floats_n
}

/// Force to keep the head out: kg 0.081 head_out_share g.
pub fn head_support_n(kg: f64, g: f64, p: &BodyParams) -> f64 {
    kg * HEAD_MASS_SHARE * p.cfg.swim_head_out_share * g
}

/// Lift a holder must supply to keep another's head out.
pub fn hold_lift_n(other: &Floater, other_gear_kg: f64, other_floats: f64, rho: f64, g: f64, p: &BodyParams) -> f64 {
    (head_support_n(other.kg, g, p) - buoyancy_n(other, other_gear_kg, other_floats, Lungs::Normal, rho, g)).max(0.0)
}

/// can_hold_other = buoyancy(holder, Normal) - head_support(holder) >= hold_lift(other).
pub fn can_hold_other(holder: &Floater, holder_gear: f64, holder_floats: f64, need_n: f64, rho: f64, g: f64, p: &BodyParams) -> bool {
    buoyancy_n(holder, holder_gear, holder_floats, Lungs::Normal, rho, g) - head_support_n(holder.kg, g, p) >= need_n
}

/// economy(skill) = 2.5 - 1.5 skill/100 (Holmer 1974; Pendergast 1977).
pub fn economy(skill: f64) -> f64 {
    2.5 - 1.5 * skill.clamp(0.0, 100.0) / 100.0
}

/// swim_met(skill, mode) = {Tread 3.5, Swim 6.0, HoldOther 9.8} economy (Compendium 18360, 18310, 18366).
pub fn swim_met(skill: f64, mode: SwimMode) -> f64 {
    let base = match mode {
        SwimMode::Tread => 3.5,
        SwimMode::Swim => 6.0,
        SwimMode::HoldOther => 9.8,
    };
    base * economy(skill)
}

/// still_speed(skill, effort) = interp(anchors, skill) * effort^(1/3) (power ~ v^3).
pub fn still_speed(skill: f64, effort: f64, p: &BodyParams) -> f64 {
    interp(&p.cfg.swim_speed_anchors, skill) * math::cbrt(effort.max(0.0))
}

/// Speed over ground: still speed + flow cos(angle between course and current).
pub fn swim_over_ground(still: f64, flow_ms: f64, angle_rad: f64) -> f64 {
    still + flow_ms * math::cos(angle_rad)
}

/// Drift (east, north), m, of a current flowing TO flow_deg.
pub fn drift(flow_ms: f64, flow_deg: f64, s: f64) -> (f64, f64) {
    let r = math::to_rad(flow_deg);
    (flow_ms * math::sin(r) * s, flow_ms * math::cos(r) * s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::units::G0;

    fn man() -> Floater {
        Floater { kg: 70.0, fat_frac: 0.2, height_m: 1.75, age: 30.0, sex: Some(Sex::Male) }
    }

    #[test]
    fn buoyancy() {
        let p = BodyParams::default();
        let full = buoyancy_n(&man(), 0.0, 0.0, Lungs::Full, 1000.0, G0);
        let empty = buoyancy_n(&man(), 0.0, 0.0, Lungs::Empty, 1000.0, G0);
        assert!(full > empty);
        assert!(empty < 0.0, "a lean body sinks at residual volume");
        let mail = gear_in_water_kg(&[SubmergedMass { kg: 10.0, density_kg_m3: 7850.0 }]);
        assert!((mail - 10.0 * (1.0 - 1000.0 / 7850.0)).abs() < 1e-12);
        assert!(buoyancy_n(&man(), mail, 0.0, Lungs::Normal, 1000.0, G0) < buoyancy_n(&man(), 0.0, 0.0, Lungs::Normal, 1000.0, G0));
        assert!(head_support_n(70.0, G0, &p) > 0.0);
        // weight and lift go with the gravity, the lift of a float aid (N) does not
        let at = |floats: f64, g: f64| buoyancy_n(&man(), mail, floats, Lungs::Normal, 1000.0, g) - floats;
        assert!((2.0 * at(0.0, G0 / 2.0) - at(0.0, G0)).abs() < 1e-9);
        assert!((2.0 * at(50.0, G0 / 2.0) - at(50.0, G0)).abs() < 1e-9);
        assert!((2.0 * hold_lift_n(&man(), 20.0, 0.0, 1000.0, G0 / 2.0, &p) - hold_lift_n(&man(), 20.0, 0.0, 1000.0, G0, &p)).abs() < 1e-9);
        assert!(buoyancy_n(&man(), 0.0, 0.0, Lungs::Normal, 1025.0, G0) > buoyancy_n(&man(), 0.0, 0.0, Lungs::Normal, 1000.0, G0));
    }

    #[test]
    fn swim_numbers() {
        let p = BodyParams::default();
        assert!((swim_met(0.0, SwimMode::Tread) - 8.75).abs() < 1e-12);
        assert!((swim_met(100.0, SwimMode::Swim) - 6.0).abs() < 1e-12);
        assert!((still_speed(60.0, 1.0, &p) - 1.0).abs() < 1e-12);
        assert_eq!(still_speed(0.0, 1.0, &p), 0.0);
        assert!((p.cfg.skill_of_speed(0.8) - 45.0).abs() < 1e-9);
        let (e, n) = drift(1.0, 90.0, 10.0);
        assert!((e - 10.0).abs() < 1e-9 && n.abs() < 1e-9);
        assert!(vital_capacity_l(1.75, 30.0, Some(Sex::Male)) > vital_capacity_l(1.75, 30.0, Some(Sex::Female)));
    }
}
