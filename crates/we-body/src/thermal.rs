//! Thermal balance (s06 3.9, thermal.py + the kernel cold_state of we-checks) with \[NEW\] 8.4:
//! frostbite from wind chill, clothing vapour permeability, heat exhaustion, vasomotor tissue
//! resistance, radiant heat pain. Chunks of 60 s, closed forms or `we_checks::cold::Cooling`; they compose.

use crate::params::BodyParams;
use crate::util::{clamp, clamp01};
use serde::{Deserialize, Serialize};
use we_checks::body_ref::{bsa_m2, Body};
pub use we_checks::cold::CLO_R;
use we_checks::cold::{
    cold_state, convection_w_m2k, slowed, wind_chill_c, ColdExposure, Cooling, Shell,
    BODY_HEAT_J_KG_K, NORMAL_CORE_C, SHIVER_MIN_C, SUSTAINED_FACTOR, TISSUE_R, WATER_CLO_FACTOR,
    WATER_H,
};
use we_contracts::body::Clothing;
use we_contracts::scales::Posture;
use we_core::math;
use we_core::scale::BodyPart;

/// Latent heat of sweat, J/kg (Wenger 1972).
pub const LATENT_J_KG: f64 = 2.426e6;
/// Maximum sweat rate, L/h (ACSM 2007).
pub const SWEAT_MAX_L_H: f64 = 2.0;
/// \[NEW\] The skin of the grown human that gives it, m2: the glands sit in the skin, so a small body gives less.
const SWEAT_MAX_SKIN_M2: f64 = 1.85;
/// Lewis relation at the reference pressure (`we_checks::cold::P_REF_HPA`), K/kPa (ASHRAE).
pub const LEWIS_K_KPA: f64 = 16.5;
/// Pressure below which `lewis` grows no more, share of the reference: 6.11 hPa, the vapour pressure at the triple
/// point of water. Under it water boils at any temperature and the relation says nothing.
pub const LEWIS_P_REL_MIN: f64 = 6.11 / we_checks::cold::P_REF_HPA;
/// Mean skin temperature, C.
pub const SKIN_C: f64 = 33.0;
/// Hypothermia stages (Durrer 2003, High Alt Med Biol 4:99).
pub const HYPO_C: f64 = 35.0;
pub const IMPAIRED_C: f64 = 32.0;
pub const UNCONSCIOUS_C: f64 = 28.0;
pub const DEATH_COLD_C: f64 = 24.0;
/// Heatstroke (ACSM 2007) and the critical maximum (Bouchama & Knochel, NEJM 2002).
pub const HEATSTROKE_C: f64 = 40.0;
pub const CRIT_MAX_C: f64 = 41.6;
pub const CRIT_MAX_S: f64 = 45.0 * 60.0;
/// Cold shock (Tipton 1989, Clin Sci 77:581; Giesbrecht 1-10-1).
pub const SHOCK_FULL_C: f64 = 15.0;
pub const SHOCK_NONE_C: f64 = 25.0;
pub const SHOCK_FULL_S: f64 = 60.0;
pub const SHOCK_END_S: f64 = 180.0;
pub const GASP_LEVEL: f64 = 0.5;
/// Hands (Giesbrecht; owner).
pub const HAND_FLOOR: f64 = 0.1;
pub const HAND_REWARM_S: f64 = 600.0;
pub const SHIVER_SPEECH_LOSS: f64 = 0.3;
pub const SHIVER_HAND_LOSS: f64 = 0.5;
/// Thermal sub-step, s.
pub const CHUNK_S: f64 = 60.0;
/// ISO 9920 clothing area factor per clo.
pub const FCL_PER_CLO: f64 = 0.31;

/// Lewis relation at a pressure, K/kPa: vapour spreads faster in thin air, 16.5 / p_rel (the inverse of the Bowen
/// term, which is proportional to the pressure). 'p_rel' everywhere below = pressure / 1013.25 hPa.
pub fn lewis(p_rel: f64) -> f64 {
    LEWIS_K_KPA / p_rel.max(LEWIS_P_REL_MIN)
}
/// h_c(wind) = max(3.1, 8.3 wind^0.6 p_rel^0.6).
pub fn h_c(wind: f64, p_rel: f64) -> f64 {
    convection_w_m2k(wind.max(0.0), p_rel.max(0.0))
}
/// air_h = h_c + 4.7 (convection + radiation).
pub fn air_h(wind: f64, p_rel: f64) -> f64 {
    h_c(wind, p_rel) + 4.7
}
/// Tetens saturation pressure, kPa.
pub fn p_sat_kpa(t: f64) -> f64 {
    0.6108 * math::exp(17.27 * t / (t + 237.3))
}
/// evap_w_m2(Ts, air, rh, wind, p_rel) = lewis h_c (p_sat(Ts) - rh p_sat(air)).
pub fn evap_w_m2(ts: f64, air: f64, rh: f64, wind: f64, p_rel: f64) -> f64 {
    lewis(p_rel) * h_c(wind, p_rel) * (p_sat_kpa(ts) - rh * p_sat_kpa(air))
}
/// e_max_w(A, air, rh, wind, p_rel, shift_c) of a nude body, W. `air` is the real air; the skin is `shift_c` warmer than
/// a human one (`ThermalIn::shift_c`), here and below.
#[allow(clippy::too_many_arguments)]
pub fn e_max_w(a: f64, air: f64, rh: f64, wind: f64, p_rel: f64, shift_c: f64) -> f64 {
    (a * evap_w_m2(SKIN_C + shift_c, air, clamp01(rh), wind, p_rel)).max(0.0)
}
/// \[NEW\] 8.4 clothed evaporative maximum, W: A dp / (1/(LR h_c fcl) + CLO_R clo/(LR i_m)).
#[allow(clippy::too_many_arguments)]
pub fn e_max_clothed_w(
    a: f64,
    air: f64,
    rh: f64,
    wind: f64,
    clo: f64,
    fcl: f64,
    i_m: f64,
    p_rel: f64,
    shift_c: f64,
) -> f64 {
    let dp = p_sat_kpa(SKIN_C + shift_c) - clamp01(rh) * p_sat_kpa(air);
    let r = 1.0 / (lewis(p_rel) * h_c(wind, p_rel) * fcl.max(1.0))
        + CLO_R * clo / (lewis(p_rel) * i_m.max(0.01));
    (a * dp / r).max(0.0)
}
/// Insensible losses (Fanger): (E_res, E_diff), W/m2, each floored at 0. // [unverified]
pub fn insensible_w_m2(m: f64, p_a: f64) -> (f64, f64) {
    (
        (1.72e-5 * m * (5867.0 - p_a)).max(0.0),
        (3.05e-3 * (5733.0 - 6.99 * m - p_a)).max(0.0),
    )
}
/// insensible_ml(M, p_a, A, s).
pub fn insensible_ml(m: f64, p_a: f64, a: f64, s: f64) -> f64 {
    let (r, d) = insensible_w_m2(m, p_a);
    a * (r + d) / LATENT_J_KG * s * 1000.0
}
/// \[NEW\] sweat_w(e_req, e_rest, skin_m2) -> (E watts, rate l/h, eff): the heat that has to go, the most that can evaporate
/// besides the insensible loss, and the skin. The wetter the skin, the more of its sweat runs off: of a share w of what
/// can evaporate 1 - w^2/2 does (ISO 7933). A soaked skin gives no more than twice what evaporates, as its glands swell
/// shut (Candas et al. 1983): sweat that cannot cool costs no water, and the core warms.
pub fn sweat_w(e_req: f64, e_rest: f64, skin_m2: f64) -> (f64, f64, f64) {
    let most = SWEAT_MAX_L_H * skin_m2 / SWEAT_MAX_SKIN_M2;
    let e = e_req.min(e_rest).max(0.0);
    if e <= 0.0 {
        return (0.0, 0.0, 1.0);
    }
    let w = (e_req / e_rest).min(1.0);
    let eff = 1.0 - w * w / 2.0;
    let rate = (e / (LATENT_J_KG * eff) * 3600.0).min(most);
    (e.min(rate / 3600.0 * LATENT_J_KG * eff), rate, eff)
}
/// wet_frac = clamp(water/hold); soak sets water = hold.
pub fn wet_frac(c: &Clothing) -> f64 {
    if c.hold_kg <= 0.0 {
        0.0
    } else {
        clamp01(c.water_kg / c.hold_kg)
    }
}
pub fn soak(c: &mut Clothing) {
    c.water_kg = c.hold_kg;
}
/// Latent heat of fusion of water, J/kg (CRC).
pub const L_FUSION_J_KG: f64 = 334_000.0;
/// \[NEW\] \[unverified\] Share of the sunlight on the ground that clothes take in: cloth of wool, linen or hide is dark
/// against the sun, as dyed and worn cloth is.
pub const SUN_ABSORBED: f64 = 0.7;
/// \[NEW\] \[unverified\] Share of the surface of a standing body that the beam of a middling sun meets (Fanger's
/// projected area factor of a standing man). Flat ground, so nothing of the sky is counted twice.
pub const SUN_PROJECTED: f64 = 0.25;

/// \[NEW\] The heat a sun of `shortwave_w_m2` on the ground lays on each m2 of a body's surface: what its clothes take
/// in of the share its stature turns to the beam. It is the radiant heat of a body out of doors
/// (`BodyEnv::heat_w_m2`, as a fire gives it indoors).
pub fn sun_on_body_w_m2(shortwave_w_m2: f64) -> f64 {
    SUN_ABSORBED * SUN_PROJECTED * shortwave_w_m2.max(0.0)
}

/// \[NEW\] What falls out of the sky wets the clothes of a body under it over `seconds`: the rain that lands on the cloth
/// (its area is `clothing_area`) soaks into it, and of the snow only what melts there — the heat that leaks out through
/// the clothes, `SKIN_C / (CLO_R max(0.1, clo))` W/m2, melts `L_FUSION_J_KG` of it for every kg; the rest lies on them dry
/// and falls off. The clothes hold no more water than `hold_kg`: the rest runs off them.
pub fn weather_soak(c: &mut Clothing, bsa: f64, precip_mm_h: f64, snow_mm_h: f64, seconds: f64) {
    if !c.worn || !(seconds > 0.0) || !(precip_mm_h > 0.0) {
        return;
    }
    let area = clothing_area(c, bsa);
    // kg on the cloth = mm/h / 3600 * s * m2
    let fell = |mm_h: f64| mm_h / 3600.0 * seconds * area;
    let snow = fell(clamp(snow_mm_h, 0.0, precip_mm_h));
    let rain = fell(precip_mm_h) - snow;
    let melt_w_m2 = SKIN_C / (CLO_R * c.clo.max(0.1));
    let melted = (melt_w_m2 * area * seconds / L_FUSION_J_KG).min(snow);
    c.water_kg = (c.water_kg + rain + melted).min(c.hold_kg);
}

/// Clothing area: given, or bsa (1 + 0.31 clo).
pub fn clothing_area(c: &Clothing, bsa: f64) -> f64 {
    c.area_m2.unwrap_or(bsa * (1.0 + FCL_PER_CLO * c.clo))
}

/// Clothing drying (dry_step): water lost in 'dt' seconds, kg.
#[allow(clippy::too_many_arguments)]
pub fn dry_step(
    c: &mut Clothing,
    dt: f64,
    air: f64,
    rh: f64,
    wind: f64,
    ext: f64,
    bsa: f64,
    p_rel: f64,
    shift_c: f64,
) -> f64 {
    if c.water_kg <= 0.0 || dt <= 0.0 {
        return 0.0;
    }
    let skin = SKIN_C + shift_c;
    let area = clothing_area(c, bsa);
    let e = if c.worn {
        let r_cl = CLO_R * c.clo;
        if r_cl <= 0.0 {
            evap_w_m2(skin, air, rh, wind, p_rel)
        } else {
            let fcl = area / bsa.max(1e-9);
            let h = air_h(wind, p_rel);
            let f = |ts: f64| {
                (skin - ts) / r_cl + ext
                    - h * (ts - air)
                    - evap_w_m2(ts, air, rh, wind, p_rel) * fcl
            };
            let td = skin - (skin - air) * r_cl / (r_cl + 1.0 / h) + ext / (1.0 / r_cl + h);
            // bracket by 1 C steps toward the sign change, then bisect
            let (mut lo, mut hi) = (td, td);
            let f0 = f(td);
            if f0 > 0.0 {
                hi = td + 1.0;
                let mut n = 0;
                while f(hi) > 0.0 && n < 200 {
                    lo = hi;
                    hi += 1.0;
                    n += 1;
                }
            } else {
                lo = td - 1.0;
                let mut n = 0;
                while f(lo) < 0.0 && n < 200 {
                    hi = lo;
                    lo -= 1.0;
                    n += 1;
                }
            }
            for _ in 0..80 {
                let mid = 0.5 * (lo + hi);
                if f(mid) > 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            evap_w_m2(0.5 * (lo + hi), air, rh, wind, p_rel)
        }
    } else {
        evap_w_m2(air, air, rh, wind, p_rel) + ext
    };
    let lost = (e.max(0.0) * area / LATENT_J_KG * dt).min(c.water_kg);
    c.water_kg -= lost;
    lost
}

/// Cold shock of an immersion.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColdShock {
    pub level: f64,
    pub gasp: bool,
    pub speech_mult: f64,
}

/// Cold shock: intensity 1 at 15 C .. 0 at 25 C, phase 1 up to 60 s, 0 from 180 s.
pub fn cold_shock(in_water: bool, water_c: Option<f64>, immersed_s: f64) -> ColdShock {
    let none = ColdShock {
        level: 0.0,
        gasp: false,
        speech_mult: 1.0,
    };
    let Some(t) = water_c.filter(|_| in_water) else {
        return none;
    };
    let intensity = clamp01((SHOCK_NONE_C - t) / (SHOCK_NONE_C - SHOCK_FULL_C));
    let phase = if immersed_s <= SHOCK_FULL_S {
        1.0
    } else if immersed_s >= SHOCK_END_S {
        0.0
    } else {
        1.0 - (immersed_s - SHOCK_FULL_S) / (SHOCK_END_S - SHOCK_FULL_S)
    };
    let level = intensity * phase;
    ColdShock {
        level,
        gasp: level >= GASP_LEVEL,
        speech_mult: 1.0 - level,
    }
}

/// Wind that chills as much in the reference air, m/s. The wind chill index and its frost limits are measured at the
/// reference pressure; forced convection takes wind and density together, (wind p_rel)^0.6.
pub fn chill_wind(wind: f64, p_rel: f64) -> f64 {
    wind * p_rel
}

/// hand_loss_s(T, in_water, wind, hand_clo, p_rel) -> seconds to numb hands (None = never).
/// Water curve as Python; 10..15 C the documented 1800 s plateau (7.6); \[NEW\] in air hands go numb
/// only at T <= hand_air_max_c or when wind chill applies (T <= 10 C, wind > 4.8 km/h), using the
/// wind-chill temperature.
pub fn hand_loss_s(
    t: f64,
    in_water: bool,
    wind: f64,
    hand_clo: f64,
    p_rel: f64,
    p: &BodyParams,
) -> Option<f64> {
    let t_eff = if in_water {
        t
    } else {
        let kmh = chill_wind(wind, p_rel) * 3.6;
        if !(t <= p.hand_air_max_c || (t <= 10.0 && kmh > 4.8)) {
            return None;
        }
        wind_chill_c(t, kmh)
    };
    let base = if t_eff <= 0.0 {
        600.0 * 35.0 / (35.0 - t_eff)
    } else if t_eff <= 10.0 {
        let w = t_eff * (35.0 - 10.0) / (10.0 * (35.0 - t_eff));
        600.0 + (1800.0 - 600.0) * w
    } else if t_eff < 15.0 {
        1800.0
    } else {
        return None;
    };
    let r_w0 = TISSUE_R + 1.0 / WATER_H;
    let r = if in_water {
        TISSUE_R + CLO_R * hand_clo * WATER_CLO_FACTOR + 1.0 / WATER_H
    } else {
        TISSUE_R + CLO_R * hand_clo + 1.0 / air_h(wind, p_rel)
    };
    Some(base * r / r_w0)
}

/// hand_function = (1 - 0.9 exposure)(1 - 0.5 shiver).
pub fn hand_function(hand_exposure: f64, shiver: f64) -> f64 {
    (1.0 - (1.0 - HAND_FLOOR) * clamp01(hand_exposure)) * (1.0 - SHIVER_HAND_LOSS * clamp01(shiver))
}

/// \[NEW\] Heat conductivity of living tissue between fat (0.21) and muscle (0.49), W/(m K) \[unverified mean\].
const TISSUE_K_W_MK: f64 = 0.35;
/// \[NEW\] Density of tissue, kg/m3.
const TISSUE_KG_M3: f64 = 1050.0;
/// \[NEW\] A shiver below this share of the most is none any more.
pub(crate) const SHIVER_GONE: f64 = 0.01;
/// \[NEW\] From this share of the most a shiver is felt and seen.
pub(crate) const SHIVER_SEEN: f64 = 0.2;

/// \[NEW\] Heat the shell of the body gives per m2 and degree its skin cools, J/(m2 K): the shell is as thick as its
/// resistance asks for, and cools on the mean half as far as the skin.
fn shell_heat_j_m2k(tissue_r: f64) -> f64 {
    TISSUE_KG_M3 * BODY_HEAT_J_KG_K * (tissue_r * TISSUE_K_W_MK) / 2.0
}

/// cold_level: 3 core < 35; 2 shiver > 0.2; 1 shiver > 0.01 or hands > 0.3; else 0.
pub fn cold_level(core: f64, shiver: f64, hand_exposure: f64) -> u8 {
    if core < HYPO_C {
        3
    } else if shiver > SHIVER_SEEN {
        2
    } else if shiver > SHIVER_GONE || hand_exposure > 0.3 {
        1
    } else {
        0
    }
}

/// cognition multiplier of core temperature (owner slope).
pub fn cognition_mult(core: f64) -> f64 {
    if core >= HEATSTROKE_C {
        0.3
    } else if core >= HYPO_C {
        1.0
    } else {
        clamp(
            1.0 - 0.7 * (HYPO_C - core) / (HYPO_C - UNCONSCIOUS_C),
            0.0,
            1.0,
        )
    }
}

/// ECCC minutes to frostbite of exposed skin by wind chill (midpoints); None above -28.
pub fn frost_limit_min(wc: f64) -> Option<f64> {
    if wc > -28.0 {
        None
    } else if wc > -40.0 {
        Some(20.0)
    } else if wc > -48.0 {
        Some(7.5)
    } else if wc > -55.0 {
        Some(3.5)
    } else {
        Some(1.5)
    }
}

/// Frost severity of exposure minutes against the limit: count of (1, 2, 4) <= minutes/limit.
pub fn frost_severity(minutes: f64, limit: f64, p: &BodyParams) -> u8 {
    let (a, b, c) = p.cfg.frost_grades;
    let r = minutes / limit;
    [a, b, c].iter().filter(|&&g| r >= g).count() as u8
}

/// \[NEW\] 8.4 parts exposed to wind: arms with less than 0.5 clo on the hands, the trunk with less than 0.3, the legs
/// with less than 0.1. `fur`, clo, lies under the clothes and on every part alike; clothes leave the head bare, so
/// only fur as thick as the hands need covers it. // [unverified]
pub fn exposed_parts(c: &Clothing, fur: f64) -> Vec<BodyPart> {
    let mut v = Vec::new();
    if fur < 0.5 {
        v.push(BodyPart::Head);
    }
    if c.hand_clo + fur < 0.5 {
        v.extend([BodyPart::LeftArm, BodyPart::RightArm]);
    }
    if c.clo + fur < 0.3 {
        v.extend([BodyPart::Chest, BodyPart::Abdomen]);
    }
    if c.clo + fur < 0.1 {
        v.extend([BodyPart::LeftLeg, BodyPart::RightLeg]);
    }
    v
}

/// \[NEW\] 8.4 tissue resistance: `shut` (`Shell::tissue_r`) cold .. tissue_r_hot when the core is 0.5 C or more above
/// set: the blood goes round the fat.
pub fn tissue_r(core: f64, t_set: f64, shut: f64, p: &BodyParams) -> f64 {
    crate::util::ramp(core - t_set, 0.0, 0.5, shut, p.tissue_r_hot.min(shut))
}

/// \[NEW\] The share of its fur a body cannot open in the warmth \[A\]: hair laid flat, bare legs, ears and nose.
pub const COAT_OPEN: f64 = 0.25;

/// Thermal state carried by the body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThermalState {
    /// Core temperature on the human scale, C: the real core less `ThermalIn::shift_c`, so that every threshold holds
    /// for every species.
    pub core_c: f64,
    /// 0..1, 1 fresh.
    pub reserve: f64,
    /// 0..1.
    pub shiver: f64,
    /// 0..1 path to numb hands.
    pub hand_exposure: f64,
    /// Seconds at or above CRIT_MAX_C.
    pub hot_s: f64,
    /// Frost exposure minutes per part (BodyPart::ALL order).
    pub frost_min: [f64; 8],
    /// Frost severity already made per part.
    pub frost_sev: [u8; 8],
    /// 0..1 radiant heat pain (fire subsystem or 8.4 radiant flux).
    pub heat_pain: f64,
}

impl Default for ThermalState {
    fn default() -> Self {
        ThermalState {
            core_c: 37.0,
            reserve: 1.0,
            shiver: 0.0,
            hand_exposure: 0.0,
            hot_s: 0.0,
            frost_min: [0.0; 8],
            frost_sev: [0; 8],
            heat_pain: 0.0,
        }
    }
}

/// Inputs of a thermal step.
#[derive(Clone, Debug, PartialEq)]
pub struct ThermalIn {
    pub in_water: bool,
    /// Share of the body surface immersed in water, 0..1 (0 = land, 1 = whole body in water). Partial
    /// immersion weights water and air heat loss, wind, radiant heat and evaporation by it. 0 with
    /// `in_water` = 1 means whole-body immersion (the pre-share form of the input).
    pub water_share: f64,
    pub air_c: Option<f64>,
    pub water_c: Option<f64>,
    pub wind: f64,
    pub rh: Option<f64>,
    /// Absorbed radiant flux, W/m2 (land only).
    pub heat_w_m2: f64,
    /// MET of the step (>= 1).
    pub met: f64,
    /// \[NEW\] Heat the body makes at rest and by this effort, W/m2 of its skin, as its energy ledger pays it
    /// (`Body::heat_w_m2`); None = that of its `shell` by the MET.
    pub own_w_m2: Option<f64>,
    /// Internal heat supply, W.
    pub extra_heat_w: f64,
    /// Set point, C.
    pub t_set: f64,
    /// Dry heat-loss multiplier (alcohol), >= 1.
    pub heat_loss: f64,
    /// Endurance capacity (shivering capacity).
    pub endurance: f64,
    /// Air pressure of the place / 1013.25 hPa.
    pub p_rel: f64,
    /// \[NEW\] How much warmer than a human the species lives, C (`PopulationParams::heat_shift_c`; 0 = human). Dry heat
    /// goes as for a human in air or water colder by this; vapour, drying and frost go by the real temperatures.
    pub shift_c: f64,
    /// \[NEW\] What the body has against the cold of its own.
    pub shell: Shell,
}

/// Something the thermal step reports.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ThermalSignal {
    Hypothermia,
    FaintCold,
    DeathCold,
    HeatExhaustion,
    Heatstroke,
    DeathHeat,
    HandsNumb,
    Frostbite(BodyPart, u8),
}

/// Output of a thermal step.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ThermalOut {
    /// (signal, seconds into the step).
    pub signals: Vec<(ThermalSignal, f64)>,
    pub sweat_ml: f64,
    pub insensible_ml: Option<f64>,
    pub gap_air: bool,
    pub gap_rh: bool,
    /// \[NEW\] Heat the body made against the cold beyond `ThermalIn::own_w_m2`, J: its food pays it. Below 0 when it is so
    /// cold that it makes less.
    pub cold_j: f64,
}

/// relax_to(core, target, tau, stop, left) -> (core, used).
pub fn relax_to(core: f64, target: f64, tau: f64, stop: f64, left: f64) -> (f64, f64) {
    let between = (core < stop && stop < target) || (target < stop && stop < core);
    if between && tau > 0.0 {
        let t_x = tau * math::ln((core - target) / (stop - target));
        if t_x < left {
            return (stop, t_x.max(0.0));
        }
    }
    if tau <= 0.0 {
        return (target, left);
    }
    (target + (core - target) * math::exp(-left / tau), left)
}

/// step_thermal: 60 s chunks (shorter when dt is short).
pub fn step_thermal(
    st: &mut ThermalState,
    cl: &mut Clothing,
    body: &Body,
    seconds: f64,
    inp: &ThermalIn,
    p: &BodyParams,
) -> ThermalOut {
    let mut out = ThermalOut::default();
    let mut done = 0.0;
    let mut ins_total = 0.0;
    let mut ins_known = false;
    while done < seconds - 1e-12 {
        let dt = (seconds - done).min(CHUNK_S);
        let (ins, sweat) = chunk(st, cl, body, dt, inp, p, done, &mut out);
        if let Some(i) = ins {
            ins_total += i;
            ins_known = true;
        }
        out.sweat_ml += sweat;
        done += dt;
    }
    if ins_known {
        out.insensible_ml = Some(ins_total);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn chunk(
    st: &mut ThermalState,
    cl: &mut Clothing,
    body: &Body,
    dt: f64,
    inp: &ThermalIn,
    p: &BodyParams,
    at0: f64,
    out: &mut ThermalOut,
) -> (Option<f64>, f64) {
    let before = st.core_c;
    let a = bsa_m2(body);
    let ws = if inp.in_water && inp.water_share <= 0.0 {
        1.0
    } else {
        inp.water_share.clamp(0.0, 1.0)
    };
    let (medium, gap_t) = match (ws > 0.0, ws < 1.0, inp.water_c, inp.air_c) {
        (_, false, Some(w), _) => (w, false),
        (false, _, _, Some(a)) => (a, false),
        (true, true, Some(w), Some(ac)) => (ws * w + (1.0 - ws) * ac, false),
        (true, _, Some(w), None) => (w, true),
        (true, _, None, Some(ac)) => (ac, true),
        (false, _, _, None) => (0.0, true),
        (true, _, None, None) => (0.0, true),
    };
    if gap_t {
        out.gap_air = true;
        let unknown = inp.water_c.is_none() && inp.air_c.is_none();
        if unknown || (ws >= 1.0 && inp.water_c.is_none()) || (ws <= 0.0 && inp.air_c.is_none()) {
            return (None, 0.0);
        }
    }
    let real = medium;
    let medium = real - inp.shift_c;
    let air_real = inp.air_c.unwrap_or(real);
    let rh = if ws >= 1.0 { None } else { inp.rh.map(clamp01) };
    if ws < 1.0 && rh.is_none() {
        out.gap_rh = true;
    }
    let wind = inp.wind * (1.0 - ws);
    let ext = inp.heat_w_m2 * (1.0 - ws);
    let p_rel = inp.p_rel;
    // drying (only the unimmersed share dries, in the air over the water)
    let mut q_dry_w = 0.0;
    if ws < 1.0 {
        if let Some(rh_d) = rh {
            let dry_dt = dt * (1.0 - ws);
            let lost = dry_step(cl, dry_dt, air_real, rh_d, wind, ext, a, p_rel, inp.shift_c);
            if cl.worn && dt > 0.0 {
                q_dry_w = LATENT_J_KG * lost / dt;
            }
        }
    }
    let h_air = air_h(wind, p_rel);
    let h = (1.0 - ws) * h_air + ws * WATER_H;
    let clo = cl.clo;
    let wclo = (1.0 - ws) + ws * WATER_CLO_FACTOR;
    let shell = &inp.shell;
    // In the warmth it opens its fur and sends the blood where there is none.
    let (coat, open) = (shell.coat_clo, COAT_OPEN * shell.coat_clo);
    let r_sober = shell.tissue_r + CLO_R * (clo + coat) * wclo + 1.0 / h;
    let heat_loss = inp.heat_loss.max(1.0);
    let r = r_sober / heat_loss;
    let met = inp.met.max(1.0);
    let env_t = medium + (ext - q_dry_w / a) / h + inp.extra_heat_w / a * r;
    let steady = shell.steady_w_m2();
    let own = inp.own_w_m2.unwrap_or(shell.basal_w_m2 * met);
    // What it can keep up in the cold at this effort.
    let kept_up = (shell.basal_w_m2 * met.max(SUSTAINED_FACTOR)).max(own);
    let amb = env_t + (kept_up - steady) * r;
    let tau = body.mass_kg * BODY_HEAT_J_KG_K * r / a;
    let endur = clamp01(inp.endurance);
    let shiver_cap = shell.shiver_w_m2() * endur;
    let spend_per_s = if endur > 0.0 {
        shiver_cap / (shell.shiver_j_m2 * endur).max(1e-9)
    } else {
        0.0
    };
    // A cooled body makes less heat of rest (`we_checks::cold::slowed`); what work makes, `amb` holds.
    let cooling = |more_w_m2: f64| Cooling {
        air_c: amb,
        rest_w_m2: steady,
        more_w_m2,
        r,
        tau_s: tau,
    };
    let work = kept_up - steady;
    let t_set = inp.t_set;
    let chills = t_set > 37.0;
    let shiver_to = if chills {
        t_set
    } else {
        t_set - (37.0 - (HYPO_C + 1.5))
    };
    // warm equilibrium
    let m_w = own;
    let asked = ((inp.t_set - env_t) / r).clamp(own, kept_up);
    let mut made = 0.0;
    let warm_ok = ws >= 1.0 || rh.is_some();
    let (e_res, e_diff, e_rest, ins_ml) = match rh {
        Some(rh) => {
            // the insensible loss follows the difference to the skin: a warmer skin counts as drier air
            let dp = 1000.0 * (p_sat_kpa(SKIN_C + inp.shift_c) - p_sat_kpa(SKIN_C));
            let p_a = rh * p_sat_kpa(air_real) * 1000.0 - dp;
            let (er, ed) = insensible_w_m2(m_w, p_a);
            let fcl = clothing_area(cl, a) / a;
            let emax = if clo + open > 0.0 {
                e_max_clothed_w(
                    a,
                    air_real,
                    rh,
                    wind,
                    clo + open,
                    fcl,
                    p.clothing_i_m,
                    p_rel,
                    inp.shift_c,
                )
            } else {
                e_max_w(a, air_real, rh, wind, p_rel, inp.shift_c)
            };
            (
                (1.0 - ws) * er,
                (1.0 - ws) * ed,
                (emax - (1.0 - ws) * ed * a).max(0.0),
                Some(insensible_ml(m_w, p_a, a, dt) * (1.0 - ws)),
            )
        }
        None => (0.0, 0.0, 0.0, None),
    };
    let r_warm =
        (tissue_r(st.core_c, t_set, shell.tissue_r, p) + CLO_R * (clo + open) * wclo + 1.0 / h)
            / heat_loss;
    let t_eq = env_t + (m_w - e_res - e_diff) * r_warm;
    let tau_warm = body.mass_kg * BODY_HEAT_J_KG_K * r_warm / a;
    let e_req = (a * (t_eq - t_set) / r_warm).max(0.0);
    let mut left = dt;
    let mut sweat_ml = 0.0;
    let mut shiver_seen: f64 = 0.0;
    let mut guard = 0;
    while left > 1e-12 && guard < 16 {
        guard += 1;
        let core = st.core_c;
        let t_cold = cooling(0.0).target_c(core);
        if core > t_set || (core == t_set && (e_req > 0.0 || t_cold >= t_set)) {
            if !warm_ok {
                break;
            }
            if core == t_set && e_req <= 0.0 {
                break; // hold
            }
            let (e, rate, eff) = if ws < 1.0 && e_req > 0.0 {
                sweat_w(e_req, e_rest, a)
            } else {
                (0.0, 0.0, 1.0)
            };
            let t_star = if e_req > 0.0 {
                t_set + (e_req - e) * r_warm / a
            } else {
                t_eq
            };
            let (c, used) = relax_to(core, t_star, tau_warm, t_set, left);
            st.core_c = c;
            made += own * used;
            let made_l = rate * used / 3600.0;
            sweat_ml += made_l * 1000.0;
            let drip = made_l * (1.0 - eff);
            if drip > 0.0 && cl.hold_kg > 0.0 {
                cl.water_kg = (cl.water_kg + drip).min(cl.hold_kg);
            }
            left -= used;
            if used <= 0.0 {
                break;
            }
        } else if chills
            && t_cold <= core
            && core < t_set
            && shiver_cap > 0.0
            && st.reserve > 0.0
            && core >= SHIVER_MIN_C
            && t_cold + shiver_cap * r > core
        {
            let span = left.min(if spend_per_s > 0.0 {
                st.reserve / spend_per_s
            } else {
                left
            });
            let c = cooling(shiver_cap).run(core, Some(t_set), span);
            let used = c.used_s;
            st.core_c = c.core_c;
            made += (work + shiver_cap) * used + steady * c.rest_s;
            st.reserve = (st.reserve - spend_per_s * used).max(0.0);
            shiver_seen = 1.0;
            left -= used;
            if used <= 0.0 {
                break;
            }
        } else if t_cold < core {
            let e = ColdExposure {
                air_c: amb,
                wind_m_s: wind,
                clo,
                hours: left / 3600.0,
                wet: ws > 0.0 && ws < 1.0,
                in_water: ws >= 1.0,
                endurance: Some(endur),
                start_c: core,
                reserve: clamp01(st.reserve),
                heat_loss,
                pressure_rel: p_rel,
                shell: *shell,
            };
            if let Ok(cs) = cold_state(body, &e, false) {
                let sh = if shiver_cap > 0.0 && st.reserve > 0.0 && core > SHIVER_MIN_C {
                    clamp01(((core - t_cold) / r) / shiver_cap)
                } else {
                    0.0
                };
                shiver_seen = shiver_seen.max(sh);
                let shivered = (clamp01(st.reserve) - cs.reserve).max(0.0);
                let rest = steady * (slowed(core) + slowed(cs.core_c)) / 2.0;
                made += (work + rest) * left + shivered * shell.shiver_j_m2 * endur;
                st.core_c = cs.core_c;
                st.reserve = cs.reserve;
            }
            left = 0.0;
        } else {
            if !warm_ok {
                break;
            }
            let shivers = st.reserve > 0.0 && (SHIVER_MIN_C..shiver_to).contains(&core);
            if shivers {
                let span = left.min(if spend_per_s > 0.0 {
                    st.reserve / spend_per_s
                } else {
                    left
                });
                let c = cooling(shiver_cap).run(core, Some(shiver_to.min(t_set)), span);
                let used = c.used_s;
                st.core_c = c.core_c.min(t_set);
                made += (work + shiver_cap) * used + steady * c.rest_s;
                st.reserve = (st.reserve - spend_per_s * used).max(0.0);
                shiver_seen = 1.0;
                left -= used;
                if used <= 0.0 {
                    break;
                }
                continue;
            }
            if t_cold <= core {
                break; // hold
            }
            let stop = if core < SHIVER_MIN_C {
                t_set.min(SHIVER_MIN_C)
            } else {
                t_set
            };
            let c = cooling(0.0).run(core, Some(stop), left);
            let used = c.used_s;
            st.core_c = c.core_c;
            made += work * used + steady * c.rest_s;
            left -= used;
            if used <= 0.0 {
                break;
            }
        }
    }
    // Where the core holds, the body makes what the air asks.
    made += asked * left;
    // A cooled body makes less than its books say it spends: that food it keeps.
    let beyond = made - own * dt;
    out.cold_j += a * if before < NORMAL_CORE_C {
        beyond
    } else {
        beyond.max(0.0)
    };
    // [NEW] reserve refills in warmth (p6 7.14 RESERVE_REFILL_H) when not shivering.
    if shiver_seen <= 0.0 && st.core_c >= shiver_to {
        st.reserve = (st.reserve + dt / (we_checks::cold::RESERVE_REFILL_H * 3600.0)).min(1.0);
    }
    // [NEW] What shivers is a shell that has cooled, not the balance of the moment.
    let r_shell = 1.0 / (1.0 / shell.tissue_r + 1.0 / (r - shell.tissue_r / heat_loss).max(1e-9));
    let gain = 1.0 - we_core::math::exp(-dt / (shell_heat_j_m2k(shell.tissue_r) * r_shell));
    st.shiver += (shiver_seen - st.shiver) * gain;
    if shiver_seen <= 0.0 && st.shiver < SHIVER_GONE {
        st.shiver = 0.0;
    }
    // hands (hands stay out of water while less than half the body is immersed)
    let hand_in_water = ws >= 0.5;
    let hand_t = if hand_in_water {
        inp.water_c.unwrap_or(real)
    } else {
        air_real
    } - inp.shift_c;
    let fur = inp.shell.coat_clo;
    match hand_loss_s(hand_t, hand_in_water, inp.wind, cl.hand_clo + fur, p_rel, p) {
        Some(loss) if loss > 0.0 => {
            let was = st.hand_exposure;
            st.hand_exposure = (st.hand_exposure + dt / loss).min(1.0);
            if was < 1.0 && st.hand_exposure >= 1.0 {
                let at = at0 + ((1.0 - was) * loss).min(dt);
                out.signals.push((ThermalSignal::HandsNumb, at));
            }
        }
        _ => st.hand_exposure = (st.hand_exposure - dt / HAND_REWARM_S).max(0.0),
    }
    // frostbite [NEW 8.4]: exposed parts above water still frost in wind chill
    if ws < 1.0 {
        let wc = wind_chill_c(air_real, chill_wind(inp.wind, p_rel) * 3.6);
        match frost_limit_min(wc).filter(|_| wc <= p.frost_wind_chill_c) {
            Some(limit) => {
                for part in exposed_parts(cl, fur) {
                    let i = part as usize;
                    st.frost_min[i] += dt / 60.0;
                    let sev = frost_severity(st.frost_min[i], limit, p);
                    if sev > st.frost_sev[i] {
                        st.frost_sev[i] = sev;
                        out.signals
                            .push((ThermalSignal::Frostbite(part, sev), at0 + dt));
                    }
                }
            }
            None => {
                for i in 0..st.frost_min.len() {
                    st.frost_min[i] = (st.frost_min[i] - dt / 60.0).max(0.0);
                    if st.frost_min[i] <= 0.0 {
                        st.frost_sev[i] = 0;
                    }
                }
            }
        }
    }
    // radiant heat pain [NEW 8.4] (the dry share takes the radiant flux)
    st.heat_pain = if ext > p.heat_pain_w_m2 {
        clamp01((ext - p.heat_pain_w_m2) / p.heat_pain_w_m2)
    } else {
        0.0
    };
    // stage events
    let after = st.core_c;
    let at = at0 + dt;
    if before >= HYPO_C && after < HYPO_C {
        out.signals.push((ThermalSignal::Hypothermia, at));
    }
    if before >= UNCONSCIOUS_C && after < UNCONSCIOUS_C {
        out.signals.push((ThermalSignal::FaintCold, at));
    }
    if after < DEATH_COLD_C {
        out.signals.push((ThermalSignal::DeathCold, at));
    }
    if before < p.heat_exhaustion_c && after >= p.heat_exhaustion_c {
        out.signals.push((ThermalSignal::HeatExhaustion, at));
    }
    if before < HEATSTROKE_C && after >= HEATSTROKE_C {
        out.signals.push((ThermalSignal::Heatstroke, at));
    }
    if after >= CRIT_MAX_C {
        st.hot_s += dt;
        if st.hot_s >= CRIT_MAX_S || after >= we_checks::combat::HEAT_DEATH_C {
            out.signals.push((ThermalSignal::DeathHeat, at));
        }
    } else {
        st.hot_s = 0.0;
    }
    (if ws >= 1.0 { None } else { ins_ml }, sweat_ml * (1.0 - ws))
}

/// Share of the body immersed in water of depth `depth_m` at posture `posture` for standing height
/// `height_m`, m. Ankle-deep water (`WadeLevel::Ankle`) wets the feet only: its whole-body share is 0
/// (the body stays on land thermally). Knee and deeper: the depth share of standing height, corrected
/// for the lower body height in kneeling/sitting or lying postures [unverified posture heights]. Full
/// water at `Swim` wade level is 1.
pub fn immersed_share(depth_m: f64, height_m: f64, posture: Posture, swim_frac: f64) -> f64 {
    use we_contracts::scales::WadeLevel;
    let d = if depth_m.is_finite() {
        depth_m.max(0.0)
    } else {
        0.0
    };
    let Some(wade) = we_contracts::env::wade_level(d, height_m, swim_frac) else {
        return 0.0;
    };
    match wade {
        WadeLevel::Dry | WadeLevel::Ankle => 0.0,
        WadeLevel::Swim => 1.0,
        _ => {
            let h = height_m.max(0.1);
            let body_h = match posture {
                Posture::LieDown | Posture::LieUp => 0.3 * h,
                Posture::Sit | Posture::Kneel => 0.6 * h,
                _ => h,
            };
            (d / body_h.max(0.05)).clamp(0.0, 1.0)
        }
    }
}

/// Soak the clothing by `wet_share` of its remaining water capacity (1 = full soak).
pub fn soak_share(c: &mut Clothing, wet_share: f64) {
    let s = wet_share.clamp(0.0, 1.0);
    if s <= 0.0 {
        return;
    }
    if s >= 1.0 {
        soak(c);
    } else {
        c.water_kg = (c.water_kg + (c.hold_kg - c.water_kg).max(0.0) * s).min(c.hold_kg);
    }
}

/// Share of clothing water capacity wetted by the place water: full immersed share, or wet feet at
/// ankle depth (up to `ANKLE_WET_MAX` [unverified] of the garment's hold).
pub const ANKLE_WET_MAX: f64 = 0.1;

pub fn clothing_wet_share(depth_m: f64, height_m: f64, posture: Posture, swim_frac: f64) -> f64 {
    use we_contracts::scales::WadeLevel;
    let s = immersed_share(depth_m, height_m, posture, swim_frac);
    if s > 0.0 {
        return s;
    }
    let d = if depth_m.is_finite() {
        depth_m.max(0.0)
    } else {
        0.0
    };
    match we_contracts::env::wade_level(d, height_m, swim_frac) {
        Some(WadeLevel::Ankle) if height_m > 0.0 => {
            let knee_m = we_contracts::env::BODY_FRACTIONS.knee * height_m;
            ANKLE_WET_MAX * (d / knee_m.max(1e-6)).clamp(0.0, 1.0)
        }
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Body {
        Body::reference(30.0).unwrap()
    }
    fn water(t: f64) -> ThermalIn {
        ThermalIn {
            own_w_m2: None,
            in_water: true,
            water_share: 1.0,
            air_c: Some(10.0),
            water_c: Some(t),
            wind: 0.0,
            rh: None,
            heat_w_m2: 0.0,
            met: 1.0,
            extra_heat_w: 0.0,
            t_set: 37.0,
            heat_loss: 1.0,
            endurance: 1.0,
            p_rel: 1.0,
            shift_c: 0.0,
            shell: Shell::default(),
        }
    }
    fn land(t: f64, rh: f64) -> ThermalIn {
        ThermalIn {
            own_w_m2: None,
            in_water: false,
            water_share: 0.0,
            air_c: Some(t),
            water_c: None,
            wind: 0.0,
            rh: Some(rh),
            ..water(0.0)
        }
    }

    #[test]
    fn immersion_matches_kernel() {
        let p = BodyParams::default();
        for clo in [0.0, 1.0] {
            let mut st = ThermalState::default();
            let mut cl = Clothing {
                clo,
                worn: true,
                ..Clothing::default()
            };
            step_thermal(&mut st, &mut cl, &body(), 1800.0, &water(5.0), &p);
            let k = cold_state(
                &body(),
                &ColdExposure {
                    clo,
                    ..ColdExposure::water(5.0, clo, 0.5)
                },
                false,
            )
            .unwrap();
            assert!(
                (st.core_c - k.core_c).abs() < 1e-3,
                "clo {clo}: {} vs {}",
                st.core_c,
                k.core_c
            );
        }
    }

    #[test]
    fn step_splitting() {
        let p = BodyParams::default();
        let run = |n: usize| {
            let mut st = ThermalState::default();
            let mut cl = Clothing {
                clo: 0.5,
                worn: true,
                ..Clothing::default()
            };
            for _ in 0..n {
                step_thermal(
                    &mut st,
                    &mut cl,
                    &body(),
                    3600.0 / n as f64,
                    &water(10.0),
                    &p,
                );
            }
            (st.core_c, st.reserve)
        };
        let (a, ra) = run(60);
        let (b, rb) = run(120);
        assert!((a - b).abs() < 1e-6 && (ra - rb).abs() < 1e-6, "{a} {b}");
    }

    #[test]
    fn cold_water_hypothermia() {
        let p = BodyParams::default();
        let mut st = ThermalState::default();
        let mut cl = Clothing {
            worn: true,
            ..Clothing::default()
        };
        let out = step_thermal(&mut st, &mut cl, &body(), 3.0 * 3600.0, &water(0.0), &p);
        assert!(out
            .signals
            .iter()
            .any(|(s, _)| *s == ThermalSignal::Hypothermia));
    }

    #[test]
    fn fire_rewarming_never_overshoots() {
        let p = BodyParams::default();
        let mut st = ThermalState {
            core_c: 34.0,
            ..ThermalState::default()
        };
        let mut cl = Clothing {
            clo: 1.0,
            worn: true,
            ..Clothing::default()
        };
        let inp = ThermalIn {
            heat_w_m2: 150.0,
            ..land(25.0, 0.5)
        };
        let mut last = st.core_c;
        for _ in 0..240 {
            step_thermal(&mut st, &mut cl, &body(), 60.0, &inp, &p);
            assert!(st.core_c <= 37.0 + 1e-9);
            assert!(st.core_c >= last - 1e-9);
            last = st.core_c;
        }
        assert!(st.core_c > 34.0);
    }

    #[test]
    fn sweat_capped() {
        let p = BodyParams::default();
        let mut st = ThermalState::default();
        let mut cl = Clothing {
            worn: true,
            ..Clothing::default()
        };
        let inp = ThermalIn {
            met: 8.0,
            ..land(35.0, 0.5)
        };
        let out = step_thermal(&mut st, &mut cl, &body(), 3600.0, &inp, &p);
        assert!(out.sweat_ml <= 2000.0 + 1e-6, "{}", out.sweat_ml);
        assert!(out.sweat_ml > 0.0);
    }

    #[test]
    fn shock_and_hands() {
        let p = BodyParams::default();
        let c = cold_shock(true, Some(2.0), 20.0);
        assert!(c.gasp && c.speech_mult == 0.0);
        assert_eq!(cold_shock(true, Some(2.0), 200.0).level, 0.0);
        assert_eq!(cold_shock(true, Some(28.0), 10.0).level, 0.0);
        assert_eq!(cold_shock(false, Some(2.0), 10.0).level, 0.0);
        assert!((hand_loss_s(0.0, true, 0.0, 0.0, 1.0, &p).unwrap() - 600.0).abs() < 1e-9);
        assert!(hand_loss_s(0.0, false, 0.0, 0.0, 1.0, &p).unwrap() > 600.0);
        assert!(hand_loss_s(20.0, true, 0.0, 0.0, 1.0, &p).is_none());
        assert!(
            hand_loss_s(10.0, false, 0.0, 0.0, 1.0, &p).is_none(),
            "still 10 C air does not numb hands [NEW]"
        );
        let mut st = ThermalState::default();
        let mut cl = Clothing {
            worn: true,
            ..Clothing::default()
        };
        let out = step_thermal(&mut st, &mut cl, &body(), 700.0, &water(1.0), &p);
        assert!(
            hand_function(st.hand_exposure, st.shiver) < 0.2,
            "{}",
            hand_function(st.hand_exposure, st.shiver)
        );
        assert!(out
            .signals
            .iter()
            .any(|(s, _)| *s == ThermalSignal::HandsNumb));
    }

    #[test]
    fn frostbite_in_wind() {
        let p = BodyParams::default();
        let mut st = ThermalState::default();
        let mut cl = Clothing {
            clo: 2.0,
            hand_clo: 0.0,
            worn: true,
            ..Clothing::default()
        };
        let inp = ThermalIn {
            wind: 10.0,
            ..land(-30.0, 0.5)
        };
        let out = step_thermal(&mut st, &mut cl, &body(), 1800.0, &inp, &p);
        assert!(out
            .signals
            .iter()
            .any(|(s, _)| matches!(s, ThermalSignal::Frostbite(BodyPart::Head, _))));
    }

    /// \[NEW\] A thick fur is no bare skin: who needs no clothes in this cold has no frost on him either.
    #[test]
    fn fur_keeps_the_frost_off() {
        let p = BodyParams::default();
        let bitten = |coat_clo: f64| {
            let mut st = ThermalState::default();
            let inp = ThermalIn {
                wind: 10.0,
                shell: Shell {
                    coat_clo,
                    ..Shell::default()
                },
                ..land(-30.0, 0.5)
            };
            let mut bare = Clothing::default();
            step_thermal(&mut st, &mut bare, &body(), 1800.0, &inp, &p);
            st.frost_sev.iter().filter(|s| **s > 0).count()
        };
        assert_eq!((bitten(0.0), bitten(10.0)), (7, 0));
    }

    #[test]
    fn misc() {
        assert_eq!(cold_level(34.0, 0.0, 0.0), 3);
        assert_eq!(cold_level(37.0, 0.5, 0.0), 2);
        assert_eq!(cognition_mult(36.0), 1.0);
        assert_eq!(cognition_mult(40.5), 0.3);
        assert!((cognition_mult(28.0) - 0.3).abs() < 1e-12);
        let (c, u) = relax_to(30.0, 40.0, 100.0, 35.0, 1e6);
        assert_eq!(c, 35.0);
        assert!((u - 100.0 * math::ln(2.0)).abs() < 1e-9);
        let mut cl = Clothing {
            clo: 1.0,
            hold_kg: 1.0,
            water_kg: 1.0,
            worn: true,
            ..Clothing::default()
        };
        let lost = dry_step(&mut cl, 3600.0, 20.0, 0.4, 1.0, 0.0, 1.8, 1.0, 0.0);
        assert!(lost > 0.0 && cl.water_kg < 1.0);
    }

    #[test]
    fn a_warm_species_feels_the_air_less_its_shift() {
        let p = BodyParams::default();
        // in water only the dry exchange counts: 27 C to a species 22 C warmer is 5 C to a human
        let core = |inp: &ThermalIn| {
            let mut st = ThermalState::default();
            let mut cl = Clothing {
                worn: true,
                ..Clothing::default()
            };
            step_thermal(&mut st, &mut cl, &body(), 3600.0, inp, &p);
            st.core_c
        };
        assert!(
            (core(&ThermalIn {
                shift_c: 22.0,
                ..water(27.0)
            }) - core(&water(5.0)))
            .abs()
                < 1e-9
        );
        // hot humid air that overheats a human at work leaves it at its own set point
        let hot = ThermalIn {
            met: 3.0,
            ..land(45.0, 0.6)
        };
        assert!(core(&hot) > 37.5, "{}", core(&hot));
        assert!(
            core(&ThermalIn {
                shift_c: 22.0,
                ..hot.clone()
            }) <= 37.0 + 1e-9
        );
        // its warm skin dries the clothes faster, and frost is a matter of the real air
        let dried = |shift: f64| {
            let mut cl = Clothing {
                clo: 1.0,
                hold_kg: 1.0,
                water_kg: 1.0,
                worn: true,
                ..Clothing::default()
            };
            dry_step(&mut cl, 600.0, 20.0, 0.4, 1.0, 0.0, 1.8, 1.0, shift)
        };
        assert!(dried(22.0) > dried(0.0));
        let mut st = ThermalState::default();
        let mut cl = Clothing {
            clo: 2.0,
            worn: true,
            ..Clothing::default()
        };
        step_thermal(
            &mut st,
            &mut cl,
            &body(),
            1800.0,
            &ThermalIn {
                wind: 5.0,
                shift_c: 60.0,
                ..land(10.0, 0.5)
            },
            &p,
        );
        assert_eq!(st.frost_sev, [0; 8], "no flesh freezes at 10 C");
    }

    #[test]
    fn the_air_of_another_planet() {
        let p = BodyParams::default();
        // still air: the floor of convection stays, sweat dries p0 / p times faster
        assert_eq!(h_c(0.0, 0.25), h_c(0.0, 1.0));
        assert!(
            (evap_w_m2(SKIN_C, 20.0, 0.5, 0.0, 0.25) / evap_w_m2(SKIN_C, 20.0, 0.5, 0.0, 1.0)
                - 4.0)
                .abs()
                < 1e-9
        );
        // wind: convection by p^0.6, evaporation by p^-0.4
        assert!((h_c(10.0, 0.5) / h_c(10.0, 1.0) - math::powf(0.5, 0.6)).abs() < 1e-12);
        assert!(
            (e_max_w(1.8, 20.0, 0.5, 10.0, 0.5, 0.0) / e_max_w(1.8, 20.0, 0.5, 10.0, 1.0, 0.0)
                - math::powf(0.5, -0.4))
            .abs()
                < 1e-9
        );
        assert!(
            e_max_clothed_w(1.8, 20.0, 0.5, 1.0, 1.0, 1.31, 0.38, 3.0, 0.0)
                < e_max_clothed_w(1.8, 20.0, 0.5, 1.0, 1.0, 1.31, 0.38, 1.0, 0.0)
        );
        assert!(
            e_max_w(1.8, 20.0, 0.5, 1.0, 0.0, 0.0).is_finite(),
            "no air at all"
        );
        let dried = |p_rel: f64| {
            let mut cl = Clothing {
                clo: 1.0,
                hold_kg: 1.0,
                water_kg: 1.0,
                worn: true,
                ..Clothing::default()
            };
            dry_step(&mut cl, 600.0, 20.0, 0.4, 1.0, 0.0, 1.8, p_rel, 0.0)
        };
        assert!(dried(0.3) > dried(1.0) && dried(1.0) > dried(3.0));
        // the same wind chills less in thin air: a head frozen at 1 bar is whole at 0.1
        let frozen = |p_rel: f64| {
            let mut st = ThermalState::default();
            let mut cl = Clothing {
                clo: 2.0,
                hand_clo: 0.0,
                worn: true,
                ..Clothing::default()
            };
            let inp = ThermalIn {
                wind: 10.0,
                p_rel,
                ..land(-25.0, 0.5)
            };
            step_thermal(&mut st, &mut cl, &body(), 1800.0, &inp, &p);
            (st.frost_sev[BodyPart::Head as usize], st.core_c)
        };
        assert!(frozen(1.0).0 > 0 && frozen(0.1).0 == 0);
        assert!(
            hand_loss_s(0.0, false, 10.0, 0.0, 0.2, &p).unwrap()
                > hand_loss_s(0.0, false, 10.0, 0.0, 1.0, &p).unwrap()
        );
    }

    /// Rain soaks the clothes of who stands in it, snow only as far as the body's own heat melts it on them, and
    /// neither wets more than they hold.
    #[test]
    fn the_rain_wets_the_clothes_and_the_snow_melts_on_them() {
        let dry = Clothing {
            clo: 1.0,
            hold_kg: 8.0,
            dry_kg: 4.0,
            worn: true,
            ..Clothing::default()
        };
        let hour = 3600.0;
        let wet = |precip: f64, snow: f64, s: f64| {
            let mut c = dry.clone();
            weather_soak(&mut c, 1.8, precip, snow, s);
            c.water_kg
        };
        // 3 mm/h of rain on 2.4 m2 of cloth for an hour
        let area = clothing_area(&dry, 1.8);
        assert!((wet(3.0, 0.0, hour) - 3.0 / 3600.0 * hour * area).abs() < 1e-12);
        // the same fall as snow: only what the heat through the clothes melts
        let melted = SKIN_C / (CLO_R * 1.0) * area * hour / L_FUSION_J_KG;
        assert!((wet(3.0, 3.0, hour) - melted).abs() < 1e-12);
        assert!(
            melted < 3.0 / 3600.0 * hour * area,
            "snow wets less than rain"
        );
        // thicker clothes let less heat out, so less of the snow melts
        let thick = {
            let mut c = Clothing {
                clo: 3.0,
                ..dry.clone()
            };
            weather_soak(&mut c, 1.8, 3.0, 3.0, hour);
            c.water_kg
        };
        assert!(thick < melted, "{thick} against {melted}");
        // a long rain soaks them and no more; nothing falls on nobody's clothes
        assert_eq!(wet(20.0, 0.0, 10.0 * hour), dry.hold_kg);
        assert_eq!(wet(0.0, 0.0, hour), 0.0);
        let mut bare = Clothing {
            worn: false,
            ..dry.clone()
        };
        weather_soak(&mut bare, 1.8, 20.0, 0.0, hour);
        assert_eq!(bare.water_kg, 0.0);
    }

    /// The sun warms a body through its clothes; a sun that is down gives nothing.
    #[test]
    fn the_sun_warms_through_the_clothes() {
        assert!((sun_on_body_w_m2(800.0) - 0.7 * 0.25 * 800.0).abs() < 1e-12);
        assert_eq!(sun_on_body_w_m2(0.0), 0.0);
    }
}
