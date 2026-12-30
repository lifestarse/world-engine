//! Fuels, spread rate, ignition and wood heat (s09 3.17: Anderson 1982, Rothermel 1972, Schroeder 1969,
//! EN ISO 18125; `fire.py`, `fire_fuel.py`).

use crate::materials;
use serde::{Deserialize, Serialize};
use we_contracts::space::Materials;
use we_core::math;

/// Chain/h -> m/s.
pub const CHAIN_H_TO_M_S: f64 = 20.1168 / 3600.0;
/// t/acre -> kg/m2.
pub const TONS_AC_TO_KG_M2: f64 = 0.2242;
/// Reference midflame wind of the Anderson tables, m/s (5 mph).
pub const REF_WIND_M_S: f64 = 2.2352;
/// Reference 1-h fuel moisture, %.
pub const REF_MOISTURE: f64 = 8.0;
/// Wind adjustment under a closed canopy (Andrews 2012 RMRS-GTR-266: 0.1-0.2).
pub const SHELTERED_WAF: f64 = 0.15;
/// Fine fuel moisture while it rains or snows, % (NFDRS, Deeming et al. 1977 INT-39 [S]).
pub const RAIN_FINE_MOISTURE: f64 = 35.0;
/// Gross calorific value of dry wood, MJ/kg (Rothermel 1972: 8000 BTU/lb).
pub const GCV_WOOD_MJ_KG: f64 = 18.608;
/// Latent heat of water at 25 deg C, MJ/kg (EN ISO 18125 / FAO-Krajnc 2015 [S]).
pub const WATER_LATENT_MJ_KG: f64 = 2.447;
/// kg water per kg dry wood per % hydrogen (EN ISO 18125 [S]).
pub const H_TO_WATER_PER_PCT: f64 = 0.0901;
/// Hydrogen in dry wood, % (EN ISO 18125 [S]).
pub const WOOD_H_PCT: f64 = 6.0;
/// Heat of resin, J/kg (Demko et al. 2022).
pub const HEAT_RESIN_J_KG: f64 = 38.59e6;
/// Flame heat flux in contact with a surface, kW/m2 (Babrauskas 2003, small flames).
pub const FLAME_CONTACT_KW_M2: f64 = 50.0;
pub const WATER_C_J_KG_K: f64 = 4186.0;
pub const WATER_LV_J_KG: f64 = 2.257e6;
pub const ICE_C_J_KG_K: f64 = 2100.0;
pub const L_FUSION_J_KG: f64 = 334_000.0;
/// Fibre saturation point, % (Wood Handbook ch. 4) [unverified].
pub const WOOD_FSP_PCT: f64 = 30.0;
/// Flame speed bound of 16 CFR 1610 class 1: 127 mm in 3.5 s.
pub const CLOTH_SPREAD_M_S: f64 = 0.127 / 3.5;
/// Shoulder-hip length / stature (Drillis & Contini 1966).
pub const GARMENT_LEN_PER_STATURE: f64 = 0.288;

/// Wildland fuel model (Anderson 1982 INT-122).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fuel {
    /// Model 1, short grass.
    Grass,
    /// Model 5, brush.
    Brush,
    /// Model 8, closed timber litter.
    Litter,
    /// Model 10, timber with litter and understory.
    Timber,
}

/// The table row of a fuel model.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FuelModel {
    pub model: u8,
    pub ros_ch_h: f64,
    pub load_t_ac: f64,
    pub depth_ft: f64,
    /// Surface-area-to-volume ratio, 1/ft.
    pub sigma_ft: f64,
    /// Moisture of extinction, %.
    pub mx_pct: f64,
    /// Wind adjustment factor 10 m -> midflame.
    pub waf: f64,
}

impl Fuel {
    pub const ALL: [Fuel; 4] = [Fuel::Grass, Fuel::Brush, Fuel::Litter, Fuel::Timber];
    pub fn model(self) -> FuelModel {
        match self {
            Fuel::Grass => FuelModel {
                model: 1,
                ros_ch_h: 78.0,
                load_t_ac: 0.74,
                depth_ft: 1.0,
                sigma_ft: 3500.0,
                mx_pct: 12.0,
                waf: 0.36,
            },
            Fuel::Brush => FuelModel {
                model: 5,
                ros_ch_h: 18.0,
                load_t_ac: 3.5,
                depth_ft: 2.0,
                sigma_ft: 2000.0,
                mx_pct: 20.0,
                waf: 0.42,
            },
            Fuel::Litter => FuelModel {
                model: 8,
                ros_ch_h: 1.6,
                load_t_ac: 5.0,
                depth_ft: 0.2,
                sigma_ft: 2000.0,
                mx_pct: 30.0,
                waf: 0.28,
            },
            Fuel::Timber => FuelModel {
                model: 10,
                ros_ch_h: 7.9,
                load_t_ac: 12.0,
                depth_ft: 1.0,
                sigma_ft: 2000.0,
                mx_pct: 25.0,
                waf: 0.36,
            },
        }
    }
    /// Reference spread rate, m/s.
    pub fn ros_ref_m_s(self) -> f64 {
        self.model().ros_ch_h * CHAIN_H_TO_M_S
    }
    /// Fuel load, kg/m2.
    pub fn load_kg_m2(self) -> f64 {
        self.model().load_t_ac * TONS_AC_TO_KG_M2
    }
    /// Flame residence time, s: 384/sigma min (Anderson 1969 INT-69).
    pub fn residence_s(self) -> f64 {
        384.0 / self.model().sigma_ft * 60.0
    }
    pub fn mx_pct(self) -> f64 {
        self.model().mx_pct
    }
}

/// Rothermel 1972 wind factor phi_w at a midflame wind, m/s.
pub fn phi_w(fuel: Fuel, midflame_m_s: f64) -> f64 {
    let f = fuel.model();
    let s = f.sigma_ft;
    let beta = (f.load_t_ac * TONS_AC_TO_KG_M2 / 4.8824) / (f.depth_ft * 32.0);
    let beta_op = 3.348 * math::powf(s, -0.8189);
    let c = 7.47 * math::exp(-0.133 * math::powf(s, 0.55));
    let b = 0.02526 * math::powf(s, 0.54);
    let e = 0.715 * math::exp(-3.59e-4 * s);
    let u = midflame_m_s.max(0.0) / 0.3048 * 60.0;
    if u <= 0.0 {
        return 0.0;
    }
    c * math::powf(u, b) * math::powf(beta / beta_op, -e)
}

/// Moisture damping eta_M(r = M/Mx) = 0 if r >= 1 else max(0, 1 - 2.59 r + 5.11 r^2 - 3.52 r^3).
pub fn eta_m(fuel: Fuel, moisture_pct: f64) -> f64 {
    let r = moisture_pct / fuel.mx_pct();
    if r >= 1.0 {
        return 0.0;
    }
    (1.0 - 2.59 * r + 5.11 * r * r - 3.52 * r * r * r).max(0.0)
}

/// Rate of spread, m/s: ROS_ref (1 + phi_w(wind10 WAF max(0, along))) / (1 + phi_w(2.2352)) eta_M(M)/eta_M(8).
/// 'along' = cos(bearing - wind_to); sheltered cells use WAF 0.15.
pub fn ros_m_s(fuel: Fuel, moisture_pct: f64, wind10_m_s: f64, along: f64, sheltered: bool) -> f64 {
    let waf = if sheltered {
        SHELTERED_WAF
    } else {
        fuel.model().waf
    };
    let wind = wind10_m_s.max(0.0) * waf * along.max(0.0);
    fuel.ros_ref_m_s() * (1.0 + phi_w(fuel, wind)) / (1.0 + phi_w(fuel, REF_WIND_M_S))
        * eta_m(fuel, moisture_pct)
        / eta_m(fuel, REF_MOISTURE)
}

/// What starts a fire.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IgnitionTool {
    /// An open flame held to the fuel: P = 1 below the moisture of extinction.
    Flame,
    /// A spark (flint and steel).
    Spark,
    /// An ember (friction).
    Ember,
}

/// Ignition probability (Schroeder 1969 in NFDRS form, Cohen & Deeming 1985 PSW-82): M >= Mx -> 0; flame -> 1;
/// spark/ember: Qig = 144.5 - 0.266 T - 0.00058 T^2 - 0.01 T M + 18.54 (1 - e^{-0.151 M}) + 6.4 M;
/// chi = (344 - Qig)/10; P = min(1, 0.000923 chi^3.6 / 50).
pub fn ignition_probability(air_c: f64, moisture_pct: f64, tool: IgnitionTool, fuel: Fuel) -> f64 {
    if moisture_pct >= fuel.mx_pct() {
        return 0.0;
    }
    if tool == IgnitionTool::Flame {
        return 1.0;
    }
    let (t, m) = (air_c, moisture_pct.max(0.0));
    let qig = 144.5 - 0.266 * t - 0.00058 * t * t - 0.01 * t * m
        + 18.54 * (1.0 - math::exp(-0.151 * m))
        + 6.4 * m;
    let chi = (344.0 - qig) / 10.0;
    if chi <= 0.0 {
        return 0.0;
    }
    (0.000923 * math::powf(chi, 3.6) / 50.0).min(1.0)
}

/// Net calorific value of wet wood per kg of wet wood, MJ/kg (EN ISO 18125 via FAO/Krajnc 2015):
/// NCV = GCV (1-w) - 2.447 w - 2.447 0.0901 6 (1-w), w = M/(1+M).
pub fn wood_ncv_mj_kg(mc_pct: f64) -> f64 {
    let m = mc_pct.max(0.0) / 100.0;
    let w = m / (1.0 + m);
    GCV_WOOD_MJ_KG * (1.0 - w)
        - WATER_LATENT_MJ_KG * w
        - WATER_LATENT_MJ_KG * H_TO_WATER_PER_PCT * WOOD_H_PCT * (1.0 - w)
}

/// Net heat per kg of DRY wood carrying its water, J/kg: NCV (1+M), floored at 0 (no self-sustaining burn above
/// about 706 % MC).
pub fn wood_ncv_dry_j_kg(mc_pct: f64) -> f64 {
    (wood_ncv_mj_kg(mc_pct) * (1.0 + mc_pct.max(0.0) / 100.0) * 1e6).max(0.0)
}

/// Heat of a torch material key, J/kg: timber NCV(0), resin 38.59 MJ/kg; None for others.
pub fn mat_heat_j_kg(mat: &str) -> Option<f64> {
    match mat {
        "timber" | "wood" => Some(wood_ncv_mj_kg(0.0) * 1e6),
        "resin" => Some(HEAT_RESIN_J_KG),
        _ => None,
    }
}

/// Equilibrium moisture of dead fine fuel, % (Simard 1968, NFDRS INT-169; T in F, H in %).
pub fn emc_pct(air_c: f64, rh_pct: f64) -> f64 {
    let t = air_c * 9.0 / 5.0 + 32.0;
    let h = rh_pct.clamp(0.0, 100.0);
    let v = if h < 10.0 {
        0.03229 + 0.281073 * h - 0.000578 * h * t
    } else if h < 50.0 {
        2.22749 + 0.160107 * h - 0.01478 * t
    } else {
        21.0606 + 0.005565 * h * h - 0.00035 * h * t - 0.483199 * h
    };
    v.max(0.0)
}

/// Fine fuel moisture at a point, %: 35 when raining or snowing outdoors, else EMC; None without humidity.
pub fn fine_moisture_pct(
    air_c: f64,
    rh_01: Option<f64>,
    precipitating: bool,
    indoors: bool,
) -> Option<f64> {
    if !indoors && precipitating {
        return Some(RAIN_FINE_MOISTURE);
    }
    rh_01.map(|h| emc_pct(air_c, h * 100.0))
}

/// Burn model of a material: thick (wood), thin (paper, cloth) or not combustible. `o2_share` is the oxygen its flame needs at
/// one atmosphere, by volume.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BurnModel {
    Thick {
        t_ig_c: f64,
        krc_kw2_s: f64,
        heat_j_kg: f64,
        o2_share: f64,
    },
    Thin {
        t_ig_c: f64,
        areal_kg_m2: f64,
        c_j_kg_k: f64,
        heat_j_kg: f64,
        o2_share: f64,
    },
    Inert,
}

/// Burn model of a material key from the table (wood thick; paper, cotton, wool thin; iron, stone inert).
pub fn burn_model(m: &dyn Materials, mat: &str) -> Option<BurnModel> {
    let o2_share = materials::low(m, mat, "loi").unwrap_or(we_core::air::OPEN_FIRE_SHARE);
    match mat {
        "wood" => Some(BurnModel::Thick {
            t_ig_c: materials::mid(m, "wood", "t_ig_c")?,
            krc_kw2_s: materials::mid(m, "wood", "krc")? / 1e6,
            heat_j_kg: wood_ncv_mj_kg(0.0) * 1e6,
            o2_share,
        }),
        "paper" | "cotton" | "wool" => Some(BurnModel::Thin {
            t_ig_c: materials::mid(m, mat, "t_ig_c")?,
            areal_kg_m2: materials::mid(m, mat, "areal_kg_m2")?,
            c_j_kg_k: materials::mid(m, mat, "c_p")?,
            heat_j_kg: materials::mid(m, mat, "heat")?,
            o2_share,
        }),
        "iron" | "stone" | "steel" | "ceramic" | "brick" => Some(BurnModel::Inert),
        _ => None,
    }
}

/// Whether a material keeps burning in an air of this partial pressure of oxygen and this whole pressure, bar: the one rule of
/// flames ([`we_core::air::flame_lives`]) at the oxygen index of the material (Horrocks & Price 2001). An unknown air hinders
/// nothing.
pub fn sustains(model: &BurnModel, air_bar: Option<(f64, f64)>) -> bool {
    let share = match model {
        BurnModel::Inert => return false,
        BurnModel::Thick { o2_share, .. } | BurnModel::Thin { o2_share, .. } => *o2_share,
    };
    air_bar.is_none_or(|(o2, whole)| we_core::air::flame_lives(share, o2, whole))
}

/// Heat to boil off one kg of water held in an item at t0, J/kg (ice warmed and melted below 0 deg C). The water
/// boils at 't_boil_c' (we_planet::atmosphere::boiling_k of the place's pressure).
pub fn water_heat_j_kg(t0_c: f64, t_boil_c: f64) -> f64 {
    if t0_c < 0.0 {
        ICE_C_J_KG_K * (-t0_c) + L_FUSION_J_KG + WATER_C_J_KG_K * t_boil_c.max(0.0) + WATER_LV_J_KG
    } else {
        WATER_C_J_KG_K * (t_boil_c - t0_c).max(0.0) + WATER_LV_J_KG
    }
}

/// Dry wood heat capacity, J/kgK: (0.1031 + 0.003867 T) 1000, T in K (Wood Handbook FPL-GTR-282 eq. 4-18).
pub fn wood_c0_j_kg_k(t_c: f64) -> f64 {
    (0.1031 + 0.003867 * (t_c + 273.15)) * 1000.0
}

/// Bound-water heat capacity term A_c = x (b1 + b2 T + b3 x) 1000, J/kgK (WH eq. 4-19), T clamped to 280-420 K,
/// x capped at the fibre saturation point.
pub fn wood_ac_j_kg_k(t_c: f64, x_pct: f64) -> f64 {
    let t = (t_c + 273.15).clamp(280.0, 420.0);
    let x = x_pct.min(WOOD_FSP_PCT);
    x * (-0.06191 + 2.36e-4 * t - 1.33e-4 * x) * 1000.0
}

/// Wet wood heat capacity, J/kgK of wet mass (WH eq. 4-18..4-20, free water above saturation).
pub fn wood_cx_j_kg_k(t_c: f64, x_pct: f64) -> f64 {
    let w = x_pct / 100.0;
    let bound = (1.0 + w.min(WOOD_FSP_PCT / 100.0)) * wood_ac_j_kg_k(t_c, x_pct);
    (wood_c0_j_kg_k(t_c) + WATER_C_J_KG_K * w + bound) / (1.0 + w)
}

/// Time to ignite an item under a flame, s (Quintiere 2006 ch. 7): thin t = (rho delta c dT + rho delta w q_w)/q'';
/// thick t = pi/4 k rho c (dT/q'')^2 (1 + E_add/(c0 dT)). None if the material does not burn; 0 if the air is
/// already above the ignition temperature. Water in the item boils off at 't_boil_c' first.
pub fn ignite_time_s(
    model: &BurnModel,
    air_c: f64,
    water_per_kg: f64,
    flux_kw_m2: f64,
    t_boil_c: f64,
) -> Option<f64> {
    let w = water_per_kg.max(0.0);
    match *model {
        BurnModel::Inert => None,
        BurnModel::Thick {
            t_ig_c, krc_kw2_s, ..
        } => {
            let dt = t_ig_c - air_c;
            if dt <= 0.0 {
                return Some(0.0);
            }
            let mut t = math::PI / 4.0 * krc_kw2_s * math::powi(dt / flux_kw_m2, 2);
            if w > 0.0 {
                let c0 = wood_c0_j_kg_k((air_c + t_ig_c) / 2.0);
                let (t1, dt1) = ((air_c + t_boil_c) / 2.0, (t_boil_c - air_c).max(0.0));
                let cx = wood_cx_j_kg_k(t1, 100.0 * w);
                let mut e_add = ((1.0 + w) * cx - wood_c0_j_kg_k(t1)) * dt1 + w * WATER_LV_J_KG;
                if air_c < 0.0 {
                    let free = (w - WOOD_FSP_PCT / 100.0).max(0.0);
                    e_add += free
                        * (water_heat_j_kg(air_c, t_boil_c)
                            - (WATER_C_J_KG_K * (t_boil_c - air_c).max(0.0) + WATER_LV_J_KG));
                }
                t *= 1.0 + e_add / (c0 * dt);
            }
            Some(t)
        }
        BurnModel::Thin {
            t_ig_c,
            areal_kg_m2,
            c_j_kg_k,
            ..
        } => {
            let dt = t_ig_c - air_c;
            if dt <= 0.0 {
                return Some(0.0);
            }
            Some(
                (areal_kg_m2 * c_j_kg_k * dt + areal_kg_m2 * w * water_heat_j_kg(air_c, t_boil_c))
                    / (flux_kw_m2 * 1000.0),
            )
        }
    }
}

/// Whether an item catches and keeps burning when a flame is held to it for hold_s.
pub fn catches(
    model: &BurnModel,
    hold_s: f64,
    air_bar: Option<(f64, f64)>,
    air_c: f64,
    water_per_kg: f64,
    t_boil_c: f64,
) -> bool {
    ignite_time_s(model, air_c, water_per_kg, FLAME_CONTACT_KW_M2, t_boil_c)
        .is_some_and(|t| hold_s >= t)
        && sustains(model, air_bar)
}

/// Time for a flame to run up a garment, s: 0.288 stature / (0.127/3.5) (16 CFR 1610 class 1).
pub fn garment_burn_s(stature_m: f64) -> f64 {
    GARMENT_LEN_PER_STATURE * stature_m / CLOTH_SPREAD_M_S
}

/// Power of a burning garment, W: mass heat / burn time.
pub fn garment_power_w(mass_kg: f64, model: &BurnModel, stature_m: f64) -> f64 {
    let heat = match model {
        BurnModel::Inert => return 0.0,
        BurnModel::Thick { heat_j_kg, .. } | BurnModel::Thin { heat_j_kg, .. } => *heat_j_kg,
    };
    let t = garment_burn_s(stature_m);
    if t > 0.0 {
        mass_kg * heat / t
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_conversions() {
        assert!((Fuel::Grass.ros_ref_m_s() - 0.4359).abs() < 1e-4);
        assert!((Fuel::Brush.ros_ref_m_s() - 0.1006).abs() < 1e-4);
        assert!((Fuel::Litter.ros_ref_m_s() - 0.00894).abs() < 1e-5);
        assert!((Fuel::Timber.ros_ref_m_s() - 0.04415).abs() < 1e-4);
        assert!((Fuel::Grass.load_kg_m2() - 0.1659).abs() < 1e-4);
        assert!((Fuel::Timber.load_kg_m2() - 2.690).abs() < 1e-3);
        assert!((Fuel::Grass.residence_s() - 6.58).abs() < 0.01);
        assert!((Fuel::Brush.residence_s() - 11.52).abs() < 0.01);
    }

    #[test]
    fn spread() {
        let wind10 = REF_WIND_M_S / Fuel::Grass.model().waf;
        assert!((ros_m_s(Fuel::Grass, 8.0, wind10, 1.0, false) - 0.4359).abs() < 1e-4);
        assert_eq!(eta_m(Fuel::Grass, 12.0), 0.0);
        assert_eq!(ros_m_s(Fuel::Grass, 12.0, 5.0, 1.0, false), 0.0);
        assert!(
            ros_m_s(Fuel::Grass, 8.0, 5.0, 1.0, false)
                > ros_m_s(Fuel::Grass, 8.0, 5.0, -1.0, false)
        );
        assert!(
            ros_m_s(Fuel::Grass, 8.0, 5.0, 1.0, true) < ros_m_s(Fuel::Grass, 8.0, 5.0, 1.0, false)
        );
        assert!(
            ros_m_s(Fuel::Grass, 4.0, 0.0, 1.0, false)
                > ros_m_s(Fuel::Grass, 10.0, 0.0, 1.0, false)
        );
    }

    #[test]
    fn ignition() {
        let p = ignition_probability(20.0, 8.0, IgnitionTool::Spark, Fuel::Grass);
        assert!(p > 0.0 && p < 1.0, "{p}");
        assert_eq!(
            ignition_probability(20.0, 8.0, IgnitionTool::Flame, Fuel::Grass),
            1.0
        );
        assert_eq!(
            ignition_probability(20.0, 12.0, IgnitionTool::Flame, Fuel::Grass),
            0.0
        );
        assert!(ignition_probability(30.0, 3.0, IgnitionTool::Spark, Fuel::Grass) > p);
    }

    #[test]
    fn wood_heat() {
        assert!((wood_ncv_mj_kg(0.0) - (18.608 - 2.447 * 0.0901 * 6.0)).abs() < 1e-12);
        assert!(wood_ncv_dry_j_kg(700.0) > 0.0);
        assert_eq!(wood_ncv_dry_j_kg(710.0), 0.0);
        assert!(wood_ncv_dry_j_kg(20.0) < wood_ncv_dry_j_kg(0.0));
        assert!(emc_pct(20.0, 30.0) > emc_pct(20.0, 5.0));
        assert_eq!(fine_moisture_pct(10.0, Some(0.5), true, false), Some(35.0));
        assert_eq!(fine_moisture_pct(10.0, None, false, false), None);
    }

    #[test]
    fn items_ignite() {
        let t = materials::table();
        let wood = burn_model(t, "wood").expect("wood row has t_ig_c and krc");
        let dry = ignite_time_s(&wood, 20.0, 0.0, FLAME_CONTACT_KW_M2, 100.0).unwrap();
        let wet = ignite_time_s(&wood, 20.0, 0.3, FLAME_CONTACT_KW_M2, 100.0).unwrap();
        assert!(dry > 0.0 && wet > dry, "{dry} {wet}");
        // under a thin air water boils at 60 C: wet wood catches sooner, dry wood does not care
        let at =
            |w: f64, boil: f64| ignite_time_s(&wood, 20.0, w, FLAME_CONTACT_KW_M2, boil).unwrap();
        assert!(at(0.3, 60.0) < wet && at(0.0, 60.0) == dry);
        assert!(
            (water_heat_j_kg(20.0, 100.0) - water_heat_j_kg(20.0, 60.0) - 40.0 * WATER_C_J_KG_K)
                .abs()
                < 1e-6
        );
        let paper = burn_model(t, "paper").expect("paper row");
        assert!(ignite_time_s(&paper, 20.0, 0.0, FLAME_CONTACT_KW_M2, 100.0).unwrap() < dry);
        assert!(burn_model(t, "iron")
            .map(|m| ignite_time_s(&m, 20.0, 0.0, 50.0, 100.0))
            .unwrap()
            .is_none());
        let wool = burn_model(t, "wool").expect("wool row");
        assert!(!sustains(&wool, Some((0.21, 1.0))) && sustains(&wool, Some((0.30, 1.0))));
        // Paper burns as an open fire does: not in the air of the Earth thinned by three times the gas.
        assert!(sustains(&paper, Some((0.21, 1.0))) && !sustains(&paper, Some((0.21, 4.0))));
        assert!(!sustains(&wool, Some((0.05, 1.0))) && sustains(&wool, None));
        assert!((garment_burn_s(1.71) - 0.288 * 1.71 / (0.127 / 3.5)).abs() < 1e-12);
        assert!(catches(&paper, 60.0, Some((0.21, 1.0)), 20.0, 0.0, 100.0));
    }
}
