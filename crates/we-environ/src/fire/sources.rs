//! Fire sources (s09 2.8, 3.17): candle, oil lamp, torch, campfire. Heat of the fuel, burn rate, power.

use super::fuel::{mat_heat_j_kg, wood_ncv_dry_j_kg, WATER_LATENT_MJ_KG, H_TO_WATER_PER_PCT};
use super::radiant::CANDLE_W;
use crate::error::{EnvResult, EnvironError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::env::PlacePhysics;
use we_core::math;
use we_core::units::ZERO_CELSIUS_K;

/// Candle burn, g/min, and paraffin heat, J/kg (Hamins, Bundy & Dillon 2005 JFPE 15:265).
pub const CANDLE_BURN_G_MIN: f64 = 0.105;
pub const HEAT_PARAFFIN_J_KG: f64 = 43.8e6;
/// Olive oil burn of a replica lamp, g/h (QUT eprints 7780).
pub const OIL_LAMP_BURN_G_H: f64 = 5.46;
/// Olive saponification and iodine values (Codex CXS 33-1981 mid-ranges).
pub const SV_OLIVE: f64 = 190.0;
pub const IV_OLIVE: f64 = 84.5;
/// Hydrogen of triolein, % (C57H104O6).
pub const OIL_H_PCT: f64 = 100.0 * 104.0 * 1.008 / (57.0 * 12.011 + 104.0 * 1.008 + 6.0 * 15.999);
/// Wood density of the Babrauskas crib law, kg/m3.
pub const CRIB_RHO: f64 = 500.0;
/// v_p = 1.24e-3/rho D^-0.6 m/s (Babrauskas 1979 COMPF2, NBS TN 991 4.2, eq. 18).
pub const VP_COEF: f64 = 1.24e-3;
/// m_p = (0.22/rho)(s/h_c)(M0/D) (eq. 19).
pub const POROUS_COEF: f64 = 0.22;
/// F = 2 for sticks and logs (eq. 16).
pub const STICK_F: f64 = 2.0;

/// Oil higher heating value, MJ/kg: 49.43 - (0.041 SV + 0.015 IV) (Demirbas 1998 Fuel 77:1117).
pub fn oil_hhv_mj_kg(sv: f64, iv: f64) -> f64 {
    49.43 - (0.041 * sv + 0.015 * iv)
}

/// Olive oil net heat, J/kg = HHV - 2.447 0.0901 H% (= 37.76 MJ/kg).
pub fn heat_oil_j_kg() -> f64 {
    (oil_hhv_mj_kg(SV_OLIVE, IV_OLIVE) - WATER_LATENT_MJ_KG * H_TO_WATER_PER_PCT * OIL_H_PCT) * 1e6
}

/// Kind of a fire source.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Candle,
    OilLamp,
    Torch,
    Campfire,
}

impl SourceKind {
    pub fn key(self) -> &'static str {
        match self {
            SourceKind::Candle => "candle",
            SourceKind::OilLamp => "oil_lamp",
            SourceKind::Torch => "torch",
            SourceKind::Campfire => "campfire",
        }
    }
}

/// Stack geometry of a campfire (firewood catalogue item).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stack {
    pub log_d_m: f64,
    pub gap_m: f64,
    pub stack_h_m: f64,
}

/// A fire source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireSource {
    pub kind: SourceKind,
    /// Fuel left (dry), kg.
    pub fuel_kg: f64,
    pub fuel0_kg: f64,
    /// Burn rate, kg/h (torch: mass / burn time of the gear catalogue); None = by the kind's law.
    #[serde(default)]
    pub burn_kg_h: Option<f64>,
    /// Material mix of a torch, kg per material key ("timber", "resin").
    #[serde(default)]
    pub mat: Option<BTreeMap<String, f64>>,
    /// Fuel moisture, % of dry mass (campfire).
    #[serde(default)]
    pub moisture_pct: f64,
    #[serde(default)]
    pub stack: Option<Stack>,
    pub lit: bool,
    /// Explicit power, W (overrides the fuel law).
    #[serde(default)]
    pub power_w: Option<f64>,
    /// \[NEW\] Position in the scene, m.
    #[serde(default)]
    pub xy: Option<(f64, f64)>,
}

impl FireSource {
    /// A new unlit source of a kind with a fuel mass.
    pub fn new(kind: SourceKind, fuel_kg: f64) -> FireSource {
        FireSource { kind, fuel_kg, fuel0_kg: fuel_kg, burn_kg_h: None, mat: None, moisture_pct: 0.0, stack: None, lit: false, power_w: None, xy: None }
    }

    /// Heat of the fuel, J/kg: torch by its material mix; lamp olive oil; candle paraffin; campfire wet-wood heat
    /// per kg dry.
    pub fn heat_j_kg(&self) -> EnvResult<f64> {
        match self.kind {
            SourceKind::Torch => {
                let mat = self.mat.as_ref().ok_or(EnvironError::Invalid { field: "torch.mat", why: "a torch needs its material mix" })?;
                let total: f64 = mat.values().sum();
                if !(total > 0.0) {
                    return Err(EnvironError::Invalid { field: "torch.mat", why: "empty mix" });
                }
                let mut h = 0.0;
                for (k, m) in mat {
                    h += m * mat_heat_j_kg(k).ok_or(EnvironError::Invalid { field: "torch.mat", why: "unknown material" })?;
                }
                Ok(h / total)
            }
            SourceKind::OilLamp => Ok(heat_oil_j_kg()),
            SourceKind::Candle => Ok(HEAT_PARAFFIN_J_KG),
            SourceKind::Campfire => Ok(wood_ncv_dry_j_kg(self.moisture_pct)),
        }
    }

    /// Burn rate, kg/h.
    pub fn burn_kg_h(&self) -> EnvResult<f64> {
        if let Some(b) = self.burn_kg_h {
            return Ok(b.max(0.0));
        }
        if let Some(p) = self.power_w {
            let h = self.heat_j_kg()?;
            return Ok(if h > 0.0 { p / h * 3600.0 } else { 0.0 });
        }
        match self.kind {
            SourceKind::Candle => Ok(CANDLE_BURN_G_MIN * 60.0 / 1000.0),
            SourceKind::OilLamp => Ok(OIL_LAMP_BURN_G_H / 1000.0),
            SourceKind::Torch => Err(EnvironError::Invalid { field: "torch.burn_kg_h", why: "a torch needs its burn rate" }),
            SourceKind::Campfire => {
                let s = self.stack.ok_or(EnvironError::Invalid { field: "campfire.stack", why: "a campfire needs its stack" })?;
                Ok(campfire_burn_kg_s(self.fuel0_kg, self.fuel_kg, s) * 3600.0)
            }
        }
    }

    /// Power, W: explicit, or burn / 3600 x heat (a candle without a rate: 76.65 W).
    pub fn power_w(&self) -> EnvResult<f64> {
        if let Some(p) = self.power_w {
            return Ok(p);
        }
        if self.kind == SourceKind::Candle && self.burn_kg_h.is_none() {
            return Ok(CANDLE_W);
        }
        Ok(self.burn_kg_h()? / 3600.0 * self.heat_j_kg()?)
    }

    /// Whether the fuel sustains burning: a campfire needs NCV_dry(moisture) > 0; explicit power always burns.
    pub fn can_burn(&self) -> bool {
        if self.power_w.is_some() || self.kind != SourceKind::Campfire {
            return true;
        }
        wood_ncv_dry_j_kg(self.moisture_pct) > 0.0
    }

    /// \[NEW\] Flame length, m, for the smoke plume and light geometry: candle 0.03, lamp 0.03, torch 0.3 (reference
    /// lengths of small flames, outside the plume law), campfire by `flame_height_m` in the place's air, floored at
    /// the stack height [unverified].
    pub fn flame_m(&self, air: &PlacePhysics, air_c: f64) -> f64 {
        match self.kind {
            SourceKind::Candle | SourceKind::OilLamp => 0.03,
            SourceKind::Torch => 0.3,
            SourceKind::Campfire => {
                let q_w = self.power_w().unwrap_or(0.0);
                let d = self.stack.map_or(0.5, |s| s.stack_h_m.max(s.log_d_m));
                flame_height_m(q_w, d, air, air_c).max(self.stack.map_or(0.3, |s| s.stack_h_m))
            }
        }
    }
}

/// Mean flame height above the fuel, m (laws/library.json fire.flame_height, Heskestad):
/// L = D (3.7 (Q / (rho cp T sqrt(g D) D^2))^0.4 - 1.02), written 3.7 (Q / (rho cp T sqrt g))^0.4 - 1.02 D, which is
/// the same and stays finite for D -> 0. Not floored: below 0 the fire is many small flames. Where there is no air
/// or no gravity the law says nothing and the height is 0.
pub fn flame_height_m(power_w: f64, d_m: f64, air: &PlacePhysics, air_c: f64) -> f64 {
    let k = air.rho_cp(air_c) * (air_c + ZERO_CELSIUS_K) * math::sqrt(air.gravity_ms2.max(0.0));
    if !(k.is_finite() && k > 0.0) {
        return 0.0;
    }
    3.7 * math::powf(power_w.max(0.0) / k, 0.4) - 1.02 * d_m
}

/// Campfire burn rate, kg/s (Babrauskas 1979): min of the surface regime (4/D) M0 v_p (m/M0)^(1-1/F),
/// v_p = 1.24e-3/rho D^-0.6, and the porosity regime (0.22/rho)(s/h_c)(M0/D).
pub fn campfire_burn_kg_s(m0_kg: f64, m_kg: f64, s: Stack) -> f64 {
    if !(m0_kg > 0.0 && m_kg > 0.0 && s.log_d_m > 0.0 && s.stack_h_m > 0.0) {
        return 0.0;
    }
    let d = s.log_d_m;
    let vp = VP_COEF / CRIB_RHO * we_core::math::powf(d, -0.6);
    let surf = 4.0 / d * m0_kg * vp * we_core::math::powf((m_kg / m0_kg).min(1.0), 1.0 - 1.0 / STICK_F);
    let por = POROUS_COEF / CRIB_RHO * (s.gap_m.max(0.0) / s.stack_h_m) * (m0_kg / d);
    surf.min(por)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert!((heat_oil_j_kg() / 1e6 - 37.76).abs() < 0.02, "{}", heat_oil_j_kg());
        let c = FireSource::new(SourceKind::Candle, 0.1);
        assert!((c.power_w().unwrap() - 76.65).abs() < 1e-9);
        let l = FireSource::new(SourceKind::OilLamp, 0.2);
        assert!((l.power_w().unwrap() - 5.46e-3 / 3600.0 * heat_oil_j_kg()).abs() < 1e-9);
        let mut t = FireSource::new(SourceKind::Torch, 0.5);
        assert!(t.power_w().is_err());
        t.burn_kg_h = Some(0.5);
        t.mat = Some([("timber".to_string(), 0.4), ("resin".to_string(), 0.1)].into_iter().collect());
        assert!(t.power_w().unwrap() > 2000.0);
    }

    /// Air of 1.2 kg/m3 at 20 C under 9.81 m/s2, as in the examples of the law.
    fn lab_air() -> PlacePhysics {
        let r_dry = 287.05;
        PlacePhysics { gravity_ms2: 9.81, pressure_bar: 1.2 * r_dry * 293.15 / 1e5, o2_bar: 0.21, r_dry, cp_j_kg_k: 1000.0 }
    }

    #[test]
    fn flame_height_follows_the_air_and_the_gravity() {
        let air = lab_air();
        assert!((flame_height_m(1e6, 1.0, &air, 20.0) - 2.539).abs() < 0.01);
        assert!((flame_height_m(1e5, 0.3, &air, 20.0) - 1.111).abs() < 0.01);
        assert!(flame_height_m(1e4, 0.0, &air, 20.0).is_finite());
        // thinner air and weaker gravity feed the flame slower: it stands taller
        let h = flame_height_m(1e5, 0.3, &air, 20.0);
        assert!(flame_height_m(1e5, 0.3, &air.at_pressure(0.5), 20.0) > h);
        assert!(flame_height_m(1e5, 0.3, &PlacePhysics { gravity_ms2: 3.7, ..air }, 20.0) > h);
        assert_eq!(flame_height_m(1e5, 0.3, &air.at_pressure(0.0), 20.0), 0.0, "no air");
    }

    #[test]
    fn campfire() {
        let mut f = FireSource::new(SourceKind::Campfire, 5.0);
        f.stack = Some(Stack { log_d_m: 0.08, gap_m: 0.05, stack_h_m: 0.3 });
        f.moisture_pct = 20.0;
        let p = f.power_w().unwrap();
        assert!(p > 1_000.0 && p < 200_000.0, "{p}");
        assert!(f.can_burn());
        assert!(f.flame_m(&lab_air(), 20.0) >= 0.3, "not below the stack");
        f.moisture_pct = 800.0;
        assert!(!f.can_burn());
        assert_eq!(campfire_burn_kg_s(5.0, 0.0, Stack { log_d_m: 0.08, gap_m: 0.05, stack_h_m: 0.3 }), 0.0);
        let s = Stack { log_d_m: 0.08, gap_m: 0.05, stack_h_m: 0.3 };
        assert!(campfire_burn_kg_s(5.0, 1.0, s) <= campfire_burn_kg_s(5.0, 5.0, s));
    }
}
