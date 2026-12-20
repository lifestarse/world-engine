//! Injury sources (s06 3.12, injury.py): severity from energy (the kernel's ratio and grade), falls,
//! burns (thermal dose), frostbite, tool slips, expected strike wounds, part functions.

use crate::types::{damage_kind, Wound};
use serde::{Deserialize, Serialize};
use we_checks::actor::{DamageKind, WOUND_FACTOR};
use we_checks::body_ref::{hit_share, Body};
use we_checks::combat::{grade, injury_ratio, kinetic_energy_j, wound_bleed_ml_min, ArmorLayer, Weapon, BLUNT_TRANSFER, VESSEL_CHANCE};
use we_checks::ids::{WoundId, WoundIds};
use we_checks::{DiceSource, RollKey};
use we_contracts::scales::WoundKind;
use we_core::math;
use we_core::scale::{BodyPart, Degree};
use we_core::time::Instant;

/// Default contact areas, cm2: blunt 40, sharp 4.
pub const BLUNT_CONTACT_CM2: f64 = 40.0;
pub const SHARP_CONTACT_CM2: f64 = 4.0;
/// Fall stopping distances, m (owner).
pub const BODY_STOP_M: f64 = 0.05;
/// Thermal dose thresholds of burn degrees, TDU (O'Sullivan & Jagger 2004, HSL/2004/04).
pub const BURN_TDU: [f64; 3] = [80.0, 240.0, 870.0];
/// Burn shock TBSA, % (ATLS 10th ed.): adult 20, child (< 14 y) 10.
pub const BURN_SHOCK_ADULT: f64 = 20.0;
pub const BURN_SHOCK_CHILD: f64 = 10.0;

/// Surfaces a body falls on.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallSurface {
    Rock,
    Wood,
    Soil,
    Sand,
    Snow,
    /// \[NEW\] deep water: falls from height onto water hit like soil above ~20 m. // [unverified]
    Water,
}

impl FallSurface {
    /// SURFACE_STOP_M (owner).
    pub fn stop_m(self) -> f64 {
        match self {
            FallSurface::Rock => 0.0,
            FallSurface::Wood => 0.01,
            FallSurface::Soil => 0.05,
            FallSurface::Sand => 0.10,
            FallSurface::Snow => 0.30,
            FallSurface::Water => 0.5,
        }
    }
}

/// Contact density factor of a kind and contact area.
pub fn density_factor(kind: DamageKind, contact_cm2: Option<f64>) -> f64 {
    match kind {
        DamageKind::Blunt => math::clamp(math::powf(BLUNT_CONTACT_CM2 / contact_cm2.unwrap_or(BLUNT_CONTACT_CM2).max(1e-6), 0.25), 0.8, 1.5),
        _ => math::clamp(math::powf(SHARP_CONTACT_CM2 / contact_cm2.unwrap_or(SHARP_CONTACT_CM2).max(1e-6), 0.25), 0.7, 1.6),
    }
}

/// (severity, ratio) of a net energy on a part.
pub fn severity_of(net_j: f64, part: BodyPart, kind: DamageKind, contact_cm2: Option<f64>, mass_kg: f64) -> (u8, f64) {
    let r = injury_ratio(net_j, part, kind, density_factor(kind, contact_cm2), mass_kg);
    (grade(r), r)
}

/// bleed_rate(sev, kind, part): burn/frost 0; crush as blunt; closed bruises 0.
pub fn bleed_rate(sev: u8, kind: WoundKind, part: BodyPart) -> f64 {
    match kind {
        WoundKind::Burn | WoundKind::Frost => 0.0,
        k => wound_bleed_ml_min(sev, damage_kind(k), part),
    }
}

/// pick_part(roll 1..100) by hit shares.
pub fn pick_part(body: &Body, roll: u8) -> BodyPart {
    we_checks::combat::pick_part(body, roll)
}

/// Result of a fall.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FallResult {
    pub energy_j: f64,
    pub net_j: f64,
    pub part: BodyPart,
    pub wound: Option<Wound>,
}

/// Fall: energy m g h; net = energy 0.05/(0.05 + stop) 0.25; grade on the part; Crush from severity 4.
/// (Sanity anchor: LD50 of falls ~4 storeys, 12-15 m; Buckman & Buckman 1991, J Trauma 31:1336.)
#[allow(clippy::too_many_arguments)]
pub fn fall(body: &Body, height_m: f64, surface: FallSurface, g: f64, part: Option<BodyPart>, dice: &DiceSource, key: &RollKey, now: Instant) -> FallResult {
    let energy = body.mass_kg * g * height_m.max(0.0);
    let net = energy * BODY_STOP_M / (BODY_STOP_M + surface.stop_m()) * BLUNT_TRANSFER;
    let part = part.unwrap_or_else(|| pick_part(body, dice.d100(&key.sub(("fall", "part")))));
    let (sev, _) = severity_of(net, part, DamageKind::Blunt, None, body.mass_kg);
    let wound = (sev > 0).then(|| {
        let kind = if sev >= 4 { WoundKind::Crush } else { WoundKind::Blunt };
        Wound::new(WoundId::derived(("fall", *key)), part, kind, sev, bleed_rate(sev, kind, part), now)
    });
    FallResult { energy_j: energy, net_j: net, part, wound }
}

/// Result of a burn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurnResult {
    pub dose_tdu: f64,
    pub degree: u8,
    pub tbsa_pct: f64,
    pub burn_shock: bool,
    pub baux: f64,
    pub wounds: Vec<Wound>,
}

/// Burn: dose = flux^(4/3) s; degree = count of (80, 240, 870) <= dose; one wound per exposed part;
/// tbsa = sum hit_share side_share for degree >= 2; burn shock raises all wounds to >= 4.
pub fn burn(body: &Body, flux_kw_m2: f64, seconds: f64, parts: &[BodyPart], side_share: f64, key: &RollKey, now: Instant) -> BurnResult {
    let dose = math::powf(flux_kw_m2.max(0.0), 4.0 / 3.0) * seconds.max(0.0);
    let degree = BURN_TDU.iter().filter(|&&t| dose >= t).count() as u8;
    let mut wounds = Vec::new();
    let mut tbsa = 0.0;
    if degree > 0 {
        for &p in parts {
            wounds.push(Wound::new(WoundId::derived(("burn", *key, p)), p, WoundKind::Burn, degree, 0.0, now));
            if degree >= 2 {
                tbsa += hit_share(body, p) * side_share.clamp(0.0, 1.0);
            }
        }
    }
    let limit = if body.age_years < 14.0 { BURN_SHOCK_CHILD } else { BURN_SHOCK_ADULT };
    let shock = tbsa >= limit;
    if shock {
        for w in &mut wounds {
            w.severity = w.severity.max(4);
        }
    }
    BurnResult { dose_tdu: dose, degree, tbsa_pct: tbsa, burn_shock: shock, baux: body.age_years + tbsa, wounds }
}

/// Minutes to frostbite (ECCC) of a wind chill; frost severity by (1, 2, 4) x limit.
pub fn frostbite(air_c: f64, wind_kmh: f64, minutes: f64, parts: &[BodyPart], grades: (f64, f64, f64), key: &RollKey, now: Instant) -> Vec<Wound> {
    let wc = we_checks::cold::wind_chill_c(air_c, wind_kmh);
    let Some(limit) = crate::thermal::frost_limit_min(wc) else { return Vec::new() };
    let r = minutes / limit;
    let sev = [grades.0, grades.1, grades.2].iter().filter(|&&g| r >= g).count() as u8;
    if sev == 0 {
        return Vec::new();
    }
    parts.iter().map(|&p| Wound::new(WoundId::derived(("frost", *key, p)), p, WoundKind::Frost, sev, 0.0, now)).collect()
}

/// Tool slip: share of the tool energy into the hand by failure degree (owner slip_share), grade;
/// sharp severity capped at 4, then a vessel roll can make it 5.
#[allow(clippy::too_many_arguments)]
pub fn tool_slip(body: &Body, degree: Degree, tool_mass_kg: f64, speed_m_s: f64, kind: DamageKind, contact_cm2: Option<f64>, part: BodyPart, shares: &[(i8, f64)], dice: &DiceSource, key: &RollKey, now: Instant) -> Option<Wound> {
    let share = shares.iter().find(|(d, _)| *d == degree.value()).map(|(_, s)| *s)?;
    let net = kinetic_energy_j(tool_mass_kg, speed_m_s) * share;
    let (mut sev, ratio) = severity_of(net, part, kind, contact_cm2, body.mass_kg);
    if kind != DamageKind::Blunt {
        sev = sev.min(4);
        let pv = 100.0 * VESSEL_CHANCE[part as usize] * (ratio / 4.0).min(1.0);
        if ratio >= 1.0 && f64::from(dice.d100(&key.sub("vessel"))) <= pv {
            sev = 5;
        }
    }
    if sev == 0 {
        return None;
    }
    let wk = match kind {
        DamageKind::Blunt => WoundKind::Blunt,
        DamageKind::Cut => WoundKind::Cut,
        DamageKind::Pierce => WoundKind::Pierce,
    };
    Some(Wound::new(WoundId::derived(("slip", *key)), part, wk, sev, bleed_rate(sev, wk, part), now))
}

/// A wound without identity (threat estimation).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WoundSketch {
    pub part: BodyPart,
    pub kind: WoundKind,
    pub severity: u8,
}

impl WoundSketch {
    pub fn to_wound(self) -> Wound {
        Wound::new(WoundId(0), self.part, self.kind, self.severity, bleed_rate(self.severity, self.kind, self.part), Instant::ZERO)
    }
}

fn wk(k: DamageKind) -> WoundKind {
    match k {
        DamageKind::Blunt => WoundKind::Blunt,
        DamageKind::Cut => WoundKind::Cut,
        DamageKind::Pierce => WoundKind::Pierce,
    }
}

/// expected_strike_wounds(weapon, speed, target, armor): [(probability, wound)] for severity > 0.
pub fn expected_strike_wounds(w: &Weapon, speed_m_s: f64, target: &Body, armor: &[ArmorLayer]) -> Vec<(f64, WoundSketch)> {
    let energy = kinetic_energy_j(w.mass_kg, speed_m_s);
    let mut out = Vec::new();
    for part in BodyPart::ALL {
        let s = hit_share(target, part) / 100.0;
        let layers: Vec<&ArmorLayer> = armor.iter().filter(|a| a.covers(part)).collect();
        let absorbed: f64 = layers.iter().map(|a| a.absorb_j[w.kind.index()]).sum();
        let blunt_net = if w.kind != DamageKind::Blunt || layers.iter().any(|a| a.rigid) {
            energy * BLUNT_TRANSFER
        } else {
            let soft: f64 = layers.iter().map(|a| a.absorb_j[0]).sum();
            (energy - soft).max(energy * BLUNT_TRANSFER)
        };
        let blunt_contact = if w.kind == DamageKind::Blunt { Some(w.contact_cm2) } else { None };
        let (sev_b, _) = severity_of(blunt_net, part, DamageKind::Blunt, blunt_contact, target.mass_kg);
        let mut rows: Vec<(f64, WoundSketch)> = Vec::new();
        if w.kind != DamageKind::Blunt && energy > absorbed {
            let (pen, ratio) = severity_of(energy - absorbed, part, w.kind, Some(w.contact_cm2), target.mass_kg);
            let pen = pen.min(4);
            let pv = if ratio >= 1.0 { VESSEL_CHANCE[part as usize] * (ratio / 4.0).min(1.0) } else { 0.0 };
            rows.push((pv, WoundSketch { part, kind: wk(w.kind), severity: 5 }));
            if pen >= sev_b {
                rows.push((1.0 - pv, WoundSketch { part, kind: wk(w.kind), severity: pen }));
            } else {
                rows.push((1.0 - pv, WoundSketch { part, kind: WoundKind::Blunt, severity: sev_b }));
            }
        } else {
            rows.push((1.0, WoundSketch { part, kind: WoundKind::Blunt, severity: sev_b }));
        }
        for (pp, ws) in rows {
            if ws.severity > 0 && pp > 0.0 {
                out.push((s * pp, ws));
            }
        }
    }
    out
}

/// Per-function shares 0..1 from wounds (s06 3.12 part_functions).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartFunctions {
    pub arm_l: f64,
    pub arm_r: f64,
    pub leg_l: f64,
    pub leg_r: f64,
    pub chest_breath: f64,
    pub mouth_speech: f64,
    pub eyes: f64,
    pub ears: f64,
    pub head: f64,
}

/// Per-part factor: prod over wounds of [WF[sev] + (1 - WF[sev]) healed]; a limb under tourniquet = 0.
pub fn part_factors(wounds: &[Wound]) -> [f64; 8] {
    let mut f = [1.0; 8];
    for w in wounds {
        let wf = WOUND_FACTOR[usize::from(w.severity.min(5))];
        f[w.part as usize] *= wf + (1.0 - wf) * w.healed.clamp(0.0, 1.0);
        if w.tourniquet_s.is_some() && w.on_limb() {
            f[w.part as usize] = 0.0;
        }
    }
    f
}

pub fn part_functions(wounds: &[Wound]) -> PartFunctions {
    let f = part_factors(wounds);
    let g = |p: BodyPart| f[p as usize];
    PartFunctions {
        arm_l: g(BodyPart::LeftArm),
        arm_r: g(BodyPart::RightArm),
        leg_l: g(BodyPart::LeftLeg),
        leg_r: g(BodyPart::RightLeg),
        chest_breath: g(BodyPart::Chest) * g(BodyPart::Abdomen),
        mouth_speech: g(BodyPart::Head) * g(BodyPart::Neck),
        eyes: g(BodyPart::Head),
        ears: g(BodyPart::Head),
        head: g(BodyPart::Head) * g(BodyPart::Neck),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_checks::combat::Catalog;
    use we_core::id::WorldSeed;

    fn man() -> Body {
        Body::reference(30.0).unwrap()
    }

    #[test]
    fn falls_scale_with_height() {
        let dice = DiceSource::new(WorldSeed(1), we_checks::DiceScope::Test);
        let low = fall(&man(), 1.0, FallSurface::Soil, 9.81, Some(BodyPart::LeftLeg), &dice, &RollKey::new("a"), Instant::ZERO);
        let high = fall(&man(), 15.0, FallSurface::Rock, 9.81, Some(BodyPart::LeftLeg), &dice, &RollKey::new("b"), Instant::ZERO);
        let s = |r: &FallResult| r.wound.as_ref().map_or(0, |w| w.severity);
        assert!(s(&high) > s(&low));
        assert!(s(&high) >= 4);
        assert_eq!(high.wound.unwrap().kind, WoundKind::Crush);
        let snow = fall(&man(), 15.0, FallSurface::Snow, 9.81, Some(BodyPart::LeftLeg), &dice, &RollKey::new("b"), Instant::ZERO);
        assert!(snow.net_j < high.net_j);
    }

    #[test]
    fn burns() {
        let none = burn(&man(), 1.0, 10.0, &[BodyPart::Chest], 0.5, &RollKey::new("x"), Instant::ZERO);
        assert_eq!(none.degree, 0);
        let bad = burn(&man(), 20.0, 60.0, &BodyPart::ALL, 1.0, &RollKey::new("y"), Instant::ZERO);
        assert_eq!(bad.degree, 3);
        assert!(bad.burn_shock);
        assert!(bad.wounds.iter().all(|w| w.severity >= 4));
        assert!((bad.tbsa_pct - 100.0).abs() < 1e-9);
    }

    #[test]
    fn frost_and_slip() {
        assert!(frostbite(-10.0, 10.0, 60.0, &[BodyPart::Head], (1.0, 2.0, 4.0), &RollKey::new("f"), Instant::ZERO).is_empty());
        let f = frostbite(-30.0, 40.0, 60.0, &[BodyPart::Head], (1.0, 2.0, 4.0), &RollKey::new("f"), Instant::ZERO);
        assert_eq!(f.len(), 1);
        assert!(f[0].severity >= 2);
        let dice = DiceSource::new(WorldSeed(1), we_checks::DiceScope::Test);
        let shares = [(-1i8, 0.1), (-2, 0.3), (-3, 0.6)];
        assert!(tool_slip(&man(), Degree::Success, 1.2, 12.0, DamageKind::Cut, Some(2.4), BodyPart::LeftArm, &shares, &dice, &RollKey::new("s"), Instant::ZERO).is_none());
        let w = tool_slip(&man(), Degree::Fumble, 1.2, 12.0, DamageKind::Cut, Some(2.4), BodyPart::LeftArm, &shares, &dice, &RollKey::new("s"), Instant::ZERO);
        assert!(w.is_some());
    }

    #[test]
    fn expected_wounds_sum_le_1() {
        let cat = Catalog::standard();
        let sword = cat.weapon("sword").unwrap();
        let rows = expected_strike_wounds(sword, sword.speed_m_s, &man(), &[]);
        let total: f64 = rows.iter().map(|r| r.0).sum();
        assert!(total <= 1.0 + 1e-9 && total > 0.0);
        let plate = cat.armor_layer("plate_2mm").unwrap().clone();
        let armored = expected_strike_wounds(sword, sword.speed_m_s, &man(), &[plate]);
        let sev = |rs: &[(f64, WoundSketch)]| rs.iter().map(|(p, w)| p * f64::from(w.severity)).sum::<f64>();
        assert!(sev(&armored) < sev(&rows));
    }

    #[test]
    fn part_function_values() {
        let mut w = Wound::new(WoundId(1), BodyPart::LeftArm, WoundKind::Cut, 3, 15.0, Instant::ZERO);
        let f = part_functions(std::slice::from_ref(&w));
        assert!((f.arm_l - 0.55).abs() < 1e-12);
        w.healed = 0.5;
        assert!((part_functions(std::slice::from_ref(&w)).arm_l - 0.775).abs() < 1e-12);
        w.tourniquet_s = Some(0.0);
        assert_eq!(part_functions(&[w]).arm_l, 0.0);
    }
}
