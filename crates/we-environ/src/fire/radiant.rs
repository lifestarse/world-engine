//! Radiant heat, light, pain and burns of flames (s09 3.17: Modak 1977 / SFPE point source, Fanger 1970,
//! API RP 521, O'Sullivan & Jagger 2004).

use crate::error::{nonneg, EnvResult};
use crate::water::pk;
use we_contracts::env::HeatSource;
use we_contracts::keys::PropKey;
use we_core::math;

/// Radiative fraction of a flame.
pub const RADIATIVE_FRACTION: f64 = 0.3;
/// Effective radiating area share of the body surface (Fanger 1970).
pub const F_EFF: f64 = 0.725;
/// Projected area factor of a standing person toward a point source (ISO 7726) [unverified].
pub const F_P: f64 = 0.3;
/// Skin and clothing absorptivity.
pub const ABSORB: f64 = 0.95;
/// Paraffin candle: 0.105 g/min at 43.8 MJ/kg (Hamins, Bundy & Dillon 2005 JFPE 15:265) -> 76.65 W.
pub const CANDLE_W: f64 = 0.105 / 1000.0 / 60.0 * 43.8e6;
/// 1 cd = 4 pi lm per candle: luminous efficacy of open flames, lm/W (0.1639).
pub const FLAME_LM_PER_W: f64 = 4.0 * math::PI / CANDLE_W;
/// \[NEW\] Distances below this are clamped (a body cannot stand inside the flame), m.
pub const MIN_DIST_M: f64 = 0.1;
/// Burn dose thresholds, TDU = (kW/m2)^(4/3) s: 1st 80, 2nd 240, 3rd 870 (O'Sullivan & Jagger 2004 HSL/2004/04).
pub const BURN_TDU: [f64; 3] = [80.0, 240.0, 870.0];
/// Flux below which no pain is felt, kW/m2 (API RP 521).
pub const PAIN_NONE_KW_M2: f64 = 1.58;
/// Time to pain at a flux, (kW/m2, s) (API RP 521).
pub const PAIN_TABLE: [(f64, f64); 8] = [(1.74, 60.0), (2.33, 40.0), (2.90, 30.0), (4.73, 16.0), (6.94, 9.0), (9.46, 6.0), (11.67, 4.0), (19.87, 2.0)];

fn dist(d: f64) -> f64 {
    d.max(MIN_DIST_M)
}

/// Radiant flux from a point source of power P at R, kW/m2: 0.3 P / (4 pi R^2) / 1000.
pub fn radiant_flux_kw_m2(power_w: f64, dist_m: f64) -> f64 {
    let r = dist(dist_m);
    RADIATIVE_FRACTION * power_w.max(0.0) / (4.0 * math::PI * r * r) / 1000.0
}

/// Heat absorbed by a body of surface area bsa from a flux, W: q 1000 bsa 0.725 0.3 0.95.
pub fn heat_absorbed_w(flux_kw_m2: f64, bsa_m2: f64) -> f64 {
    flux_kw_m2 * 1000.0 * bsa_m2.max(0.0) * F_EFF * F_P * ABSORB
}

/// Illuminance from an open flame of power P at R, lux: 0.1639 P / (4 pi R^2).
pub fn flame_lux(power_w: f64, dist_m: f64) -> f64 {
    let r = dist(dist_m);
    FLAME_LM_PER_W * power_w.max(0.0) / (4.0 * math::PI * r * r)
}

/// The heat source a body at a distance sees.
pub fn source_effect(kind: PropKey, power_w: f64, dist_m: f64, bsa_m2: f64) -> EnvResult<HeatSource> {
    nonneg(power_w, "power_w")?;
    nonneg(dist_m, "dist_m")?;
    let q = radiant_flux_kw_m2(power_w, dist_m);
    Ok(HeatSource { kind, power_w, dist_m, heat_w: heat_absorbed_w(q, bsa_m2), lux: flame_lux(power_w, dist_m) })
}

/// A plain fire source near a point (kind key, distance, power).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SourceAt {
    pub kind: PropKey,
    pub dist_m: f64,
    pub power_w: f64,
}

impl SourceAt {
    pub fn new(kind: &'static str, dist_m: f64, power_w: f64) -> SourceAt {
        SourceAt { kind: pk(kind), dist_m, power_w }
    }
}

/// Effects of several sources on a body, in input order.
pub fn source_effects(sources: &[SourceAt], bsa_m2: f64) -> EnvResult<Vec<HeatSource>> {
    sources.iter().map(|s| source_effect(s.kind.clone(), s.power_w, s.dist_m, bsa_m2)).collect()
}

/// Seconds to pain under a flux (API RP 521): none at or below 1.58 kW/m2; log-log interpolation in the table;
/// outside it t = t_edge (q_edge/q)^(4/3).
pub fn pain_seconds(flux_kw_m2: f64) -> Option<f64> {
    let q = flux_kw_m2;
    if !(q > PAIN_NONE_KW_M2) {
        return None;
    }
    let first = PAIN_TABLE[0];
    let last = PAIN_TABLE[PAIN_TABLE.len() - 1];
    if q < first.0 {
        return Some(first.1 * math::powf(first.0 / q, 4.0 / 3.0));
    }
    if q > last.0 {
        return Some(last.1 * math::powf(last.0 / q, 4.0 / 3.0));
    }
    let xs: Vec<f64> = PAIN_TABLE.iter().map(|p| p.0).collect();
    let ys: Vec<f64> = PAIN_TABLE.iter().map(|p| p.1).collect();
    Some(math::interp_loglog(&xs, &ys, q))
}

/// Thermal dose, TDU: q^(4/3) t.
pub fn burn_dose(flux_kw_m2: f64, seconds: f64) -> f64 {
    math::powf(flux_kw_m2.max(0.0), 4.0 / 3.0) * seconds.max(0.0)
}

/// Burn degree of a dose: 3, 2, 1 or None.
pub fn burn_degree(dose_tdu: f64) -> Option<u8> {
    if dose_tdu >= BURN_TDU[2] {
        Some(3)
    } else if dose_tdu >= BURN_TDU[1] {
        Some(2)
    } else if dose_tdu >= BURN_TDU[0] {
        Some(1)
    } else {
        None
    }
}

/// Burnt body surface, %: sum of exposed part shares (percent) x 0.5 (one side faces the fire).
pub fn burn_area_pct(exposed_share_pct: &[f64]) -> f64 {
    exposed_share_pct.iter().map(|s| s.max(0.0)).sum::<f64>() * 0.5
}

/// ABA severity 1..4: 1st degree 1; 2nd: < 10 % 2, <= 20 % 3, else 4; 3rd: < 2 % 2, <= 10 % 3, else 4.
pub fn aba_severity(degree: u8, area_pct: f64) -> u8 {
    match degree {
        0 => 0,
        1 => 1,
        2 => {
            if area_pct < 10.0 {
                2
            } else if area_pct <= 20.0 {
                3
            } else {
                4
            }
        }
        _ => {
            if area_pct < 2.0 {
                2
            } else if area_pct <= 10.0 {
                3
            } else {
                4
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candle_and_efficacy() {
        assert!((CANDLE_W - 76.65).abs() < 1e-9);
        assert!((FLAME_LM_PER_W - 0.1639).abs() < 1e-4);
        // a candle gives 1 cd: 1 lux at 1 m
        assert!((flame_lux(CANDLE_W, 1.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn flux_heat_pain_burn() {
        let q = radiant_flux_kw_m2(100_000.0, 2.0);
        assert!((q - 0.3 * 100_000.0 / (16.0 * math::PI) / 1000.0).abs() < 1e-12);
        let h = source_effect(pk("campfire"), 20_000.0, 1.5, 1.8).unwrap();
        assert!(h.heat_w > 0.0 && h.lux > 0.0);
        assert!(source_effect(pk("x"), -1.0, 1.0, 1.8).is_err());
        assert_eq!(pain_seconds(1.5), None);
        assert_eq!(pain_seconds(2.33), Some(40.0));
        assert!((pain_seconds(19.87).unwrap() - 2.0).abs() < 1e-12);
        assert!(pain_seconds(40.0).unwrap() < 2.0);
        assert!(pain_seconds(1.6).unwrap() > 60.0);
        let p = pain_seconds(3.5).unwrap();
        assert!(p < 30.0 && p > 16.0);
        assert_eq!(burn_degree(burn_dose(10.0, 1.0)), None);
        assert_eq!(burn_degree(burn_dose(10.0, 20.0)), Some(2));
        assert_eq!(burn_degree(1000.0), Some(3));
        assert_eq!(aba_severity(2, 9.0), 2);
        assert_eq!(aba_severity(2, 15.0), 3);
        assert_eq!(aba_severity(3, 1.0), 2);
        assert_eq!(aba_severity(3, 12.0), 4);
        assert_eq!(burn_area_pct(&[9.0, 18.0]), 13.5);
    }
}
