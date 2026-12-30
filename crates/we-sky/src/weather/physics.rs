//! Pure atmospheric physics (p4 3.1). No allocation; re-exported for bodies, hydrology and the sky.
//! The astronomical helpers (declination, elevation, insolation) live in `crate::astro` and are
//! re-exported here so weather and lighting share one implementation.

pub use crate::astro::{
    day_fraction, declination_at_year_fraction as declination_rad, diurnal_forcing,
    sun_elevation_deg,
};
use we_core::math::{self, PI};

/// Standard gravity, m/s^2.
pub const G0: f64 = we_core::units::G0;
/// Hectopascals in one bar: the one conversion between the planet's `pressure_bar` and the weather's hPa.
pub const HPA_PER_BAR: f64 = 1000.0;
/// Pascals in one bar.
pub const PA_PER_BAR: f64 = 1.0e5;
/// Reference only: specific gas constant of the Earth's dry air, J/(kg K). A planet passes its own
/// (`PlanetParams::r_dry`).
pub const R_DRY: f64 = 287.05;
/// Water triple-point vapour pressure, hPa.
pub const TRIPLE_HPA: f64 = 6.112;
/// Reference only: heat capacity of the Earth's dry air, J/(kg K). A planet passes its own (PlanetParams::cp_j_kg_k).
pub const CP_DRY: f64 = 1005.0;
/// Gas constant of water vapour, J/(kg K).
pub const R_VAPOUR: f64 = 461.5;
/// Step of a lifted parcel in ln p.
const LIFT_STEP: f64 = 0.05;
/// Steps of a lifted parcel: to a tenth of the pressure at the ground.
pub const LIFT_STEPS: usize = 47;
/// The column is cold and stable above the level where it has this share of its temperature at the ground (as in the pressure of a site).
const TOP_SHARE: f64 = 0.72;
/// Ground flashes per joule of CAPE times rain (laws/library.json, lightning.ground_flash_density).
pub const FLASH_PER_J: f64 = 1.3e-11;
/// CAPE without flashes over sea, J/kg (same formula, Cheng et al. 2021).
pub const SEA_CAPE_J_KG: f64 = 225.0;
/// Thunder is reliably heard to this distance, km. [unverified]
pub const THUNDER_HEARD_KM: f64 = 8.0;

/// Saturation vapour pressure over water (Buck 1996), hPa.
pub fn es_water_hpa(tc: f64) -> f64 {
    let t = tc.clamp(-80.0, 200.0);
    6.1121 * math::exp((18.678 - t / 234.5) * (t / (257.14 + t)))
}

/// Saturation vapour pressure over ice (Buck 1996), hPa.
pub fn es_ice_hpa(tc: f64) -> f64 {
    let t = tc.clamp(-100.0, 0.0);
    6.1115 * math::exp((23.036 - t / 333.7) * (t / (279.82 + t)))
}

/// Saturation vapour pressure: water at or above 0 C, ice below.
pub fn es_hpa(tc: f64) -> f64 {
    if tc >= 0.0 {
        es_water_hpa(tc)
    } else {
        es_ice_hpa(tc)
    }
}

/// Dew point over water by Newton inversion of Buck (6 iterations, Magnus-type Jacobian), C.
pub fn dew_point_c(e_hpa: f64) -> f64 {
    let e = e_hpa.max(1e-6);
    let l = math::ln(e / 6.1121);
    let mut t = 243.5 * l / (17.67 - l);
    for _ in 0..6 {
        let f = es_water_hpa(t);
        let df = f * 17.67 * 243.5 / ((t + 243.5) * (t + 243.5));
        t -= (f - e) / df.max(1e-9);
        t = t.clamp(-100.0, 200.0);
    }
    t
}

/// Wet-bulb temperature (Stull 2011), C; never above the air temperature.
pub fn wet_bulb_c(tc: f64, rh_pct: f64) -> f64 {
    let rh = rh_pct.clamp(1.0, 100.0);
    let tw = tc * math::atan(0.151_977 * math::sqrt(rh + 8.313_659)) + math::atan(tc + rh)
        - math::atan(rh - 1.676_331)
        + 0.003_918_38 * math::powf(rh, 1.5) * math::atan(0.023_101 * rh)
        - 4.686_035;
    tw.min(tc)
}

/// Latent heat of water at a temperature, J/kg: of vaporisation from 0 C on, of sublimation below.
pub fn latent_j_kg(tc: f64) -> f64 {
    if tc >= 0.0 {
        2.501e6 - 2361.0 * tc.min(200.0)
    } else {
        2.834e6
    }
}

/// \[NEW\] Relative humidity left, against what it was, when air of `from_c` is warmed to `to_c` and gets no water; 1 = it was cooled.
pub fn same_vapour(from_c: f64, to_c: f64) -> f64 {
    (es_hpa(from_c.min(to_c)) / es_hpa(to_c).max(1e-9)).min(1.0)
}

/// The air of a planet with water vapour in it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MoistAir {
    pub r_dry: f64,
    pub cp_j_kg_k: f64,
}

impl MoistAir {
    fn eps(&self) -> f64 {
        self.r_dry / R_VAPOUR
    }

    /// Vapour per dry air, kg/kg. The vapour must be below the pressure; callers keep it at half of it or less.
    pub fn mixing(&self, e_hpa: f64, p_hpa: f64) -> f64 {
        self.eps() * e_hpa / (p_hpa - e_hpa)
    }

    /// \[NEW\] The most vapour air of `tc` can hold and still lie on the ground, hPa: with the energy of air that is full at
    /// `full_c`. Air with more rises, rains out and cooler air comes down.
    pub fn most_vapour(&self, tc: f64, full_c: f64, p_hpa: f64) -> f64 {
        if tc <= full_c {
            return es_hpa(tc);
        }
        let dries = self.cp_j_kg_k * p_hpa / (self.eps() * latent_j_kg(full_c));
        (es_hpa(full_c) - dries * (tc - full_c)).max(0.0)
    }

    /// Water evaporates into the air at constant energy until the relative humidity is rh (0..=1) or the vapour is half the
    /// pressure; share (0..=1) is the part of that way that is gone. Returns (temperature C, vapour hPa). Air that is moister already stays as it is.
    pub fn moisten(&self, tc: f64, e_hpa: f64, p_hpa: f64, rh: f64, share: f64) -> (f64, f64) {
        let cap = 0.5 * p_hpa;
        let target = |t: f64| (rh * es_hpa(t)).min(cap);
        if !(p_hpa > 0.0) || !(share > 0.0) || target(tc) <= e_hpa {
            return (tc, e_hpa);
        }
        let k = self.cp_j_kg_k / latent_j_kg(tc);
        let w0 = self.mixing(e_hpa, p_hpa);
        // At lo even the target of the warm air is paid for, at hi nothing is.
        let (mut lo, mut hi) = (tc - (self.mixing(target(tc), p_hpa) - w0) / k, tc);
        for _ in 0..40 {
            let mid = 0.5 * (lo + hi);
            if self.mixing(target(mid), p_hpa) - w0 < k * (tc - mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let cooled = share * (tc - 0.5 * (lo + hi));
        let w = w0 + k * cooled;
        (tc - cooled, w * p_hpa / (self.eps() + w))
    }

    /// Temperatures of a parcel lifted from the ground, K: LIFT_STEPS + 1 values at pressures p exp(-0.05 i). Dry until it is saturated, then with the heat of its condensing vapour.
    pub fn lift(&self, tc: f64, e_hpa: f64, p_hpa: f64) -> Vec<f64> {
        let w = self.mixing(e_hpa, p_hpa);
        let mut t = tc + 273.15;
        let mut out = Vec::with_capacity(LIFT_STEPS + 1);
        out.push(t);
        let mut wet = false;
        for i in 0..LIFT_STEPS {
            let p = p_hpa * math::exp(-LIFT_STEP * i as f64);
            let full = |t: f64| self.mixing(es_hpa(t - 273.15).min(0.5 * p), p);
            wet = wet || w >= full(t);
            let fall = if wet {
                let rate = |t: f64| {
                    let (ws, l) = (full(t), latent_j_kg(t - 273.15));
                    (self.r_dry * t + l * ws)
                        / (self.cp_j_kg_k + l * l * ws * self.eps() / (self.r_dry * t * t))
                };
                let first = rate(t);
                0.5 * (first + rate(t - LIFT_STEP * first))
            } else {
                self.r_dry / self.cp_j_kg_k * t
            };
            t -= LIFT_STEP * fall;
            out.push(t);
        }
        out
    }

    /// Energy that lifts a parcel, J/kg. parcel_k and day_k are lift() of the hour and of the mean air of the day. The column
    /// has the planet's lapse from day_k[0] (lapse_ln_p = lapse r_dry / g, as the exponent of T over p), but is nowhere colder than the lifted mean air: it would have turned over.
    pub fn cape_j_kg(&self, parcel_k: &[f64], day_k: &[f64], lapse_ln_p: f64) -> f64 {
        let Some(&ground) = day_k.first() else {
            return 0.0;
        };
        let mut sum = 0.0;
        for (i, (up, day)) in parcel_k.iter().zip(day_k).enumerate().skip(1) {
            let column = ground * math::exp(-lapse_ln_p * LIFT_STEP * i as f64);
            if column < TOP_SHARE * ground {
                break;
            }
            sum += self.r_dry * (up - column.max(*day)).max(0.0) * LIFT_STEP;
        }
        sum
    }
}

/// Ground flashes per km2 and hour from the instability and the rain of showers, mm/h.
pub fn ground_flashes_km2_h(cape_j_kg: f64, shower_mm_h: f64, sea: bool) -> f64 {
    let cape = cape_j_kg - if sea { SEA_CAPE_J_KG } else { 0.0 };
    // 1 mm/h is 1/3600 kg/(m2 s) and an hour 3600 s: they cancel; 1e6 m2 are 1 km2.
    FLASH_PER_J * 1e6 * cape.max(0.0) * shower_mm_h.max(0.0)
}

/// Whether thunder is heard: at least one flash is expected in the hour within THUNDER_HEARD_KM.
pub fn thunder_heard(flashes_km2_h: f64) -> bool {
    flashes_km2_h * PI * THUNDER_HEARD_KM * THUNDER_HEARD_KM >= 1.0
}

/// Snow share of precipitation by wet bulb: 50 % at +0.8 C.
pub fn snow_fraction(tw_c: f64) -> f64 {
    1.0 / (1.0 + math::exp(((tw_c - 0.8) / 0.45).clamp(-30.0, 30.0)))
}

fn wind_chill_raw(tc: f64, v_kmh: f64) -> f64 {
    let p = math::powf(v_kmh, 0.16);
    13.12 + 0.6215 * tc - 11.37 * p + 0.3965 * tc * p
}

/// Wind chill (Canada/US 2001), C: the air temperature above 10 C or below 4.8 km/h.
pub fn wind_chill_c(tc: f64, wind_ms: f64) -> f64 {
    let v = wind_ms * 3.6;
    if tc > 10.0 || v < 4.8 {
        tc
    } else {
        wind_chill_raw(tc, v)
    }
}

fn smooth01(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Heat index (NWS simple formula, Rothfusz regression and adjustments, smoothly blended), C.
pub fn heat_index_c(tc: f64, rh_pct: f64) -> f64 {
    // NaN or infinite input passes through (no clamp with non-finite bounds, which would panic).
    if !tc.is_finite() || tc <= 20.0 {
        return tc;
    }
    let f = tc * 9.0 / 5.0 + 32.0;
    let r = rh_pct.clamp(0.0, 100.0);
    let simple = 0.5 * (f + 61.0 + (f - 68.0) * 1.2 + r * 0.094);
    let mut hi = -42.379 + 2.049_015_23 * f + 10.143_331_27 * r
        - 0.224_755_41 * f * r
        - 6.837_83e-3 * f * f
        - 5.481_717e-2 * r * r
        + 1.228_74e-3 * f * f * r
        + 8.5282e-4 * f * r * r
        - 1.99e-6 * f * f * r * r;
    if r < 13.0 && f <= 112.0 {
        hi -= (13.0 - r) / 4.0 * math::sqrt((17.0 - (f - 95.0).abs()).max(0.0) / 17.0);
    } else if r > 85.0 && f <= 87.0 {
        hi += (r - 85.0) / 10.0 * (87.0 - f) / 5.0;
    }
    let nws = simple + smooth01((f - 77.0) / 6.0) * (hi - simple);
    let nws_c = (nws - 32.0) * 5.0 / 9.0;
    let out = tc + smooth01((tc - 20.0) / 7.0) * (nws_c - tc);
    out.clamp(tc - 8.0, tc + 22.0)
}

/// Feels-like temperature, C: wind chill when cold, heat index when warm, blended between 10 and 15 C.
pub fn feels_like_c(tc: f64, rh_pct: f64, wind_ms: f64) -> f64 {
    let v = wind_ms * 3.6;
    if tc <= 10.0 {
        return wind_chill_c(tc, wind_ms);
    }
    let hot = heat_index_c(tc, rh_pct);
    if tc >= 15.0 || v < 4.8 {
        return hot;
    }
    let chill = wind_chill_raw(tc, v);
    chill + (tc - 10.0) / 5.0 * (hot - chill)
}

/// Barometric pressure at height, hPa, under a gravity in standard gravities; isothermal above the
/// level where the temperature reaches `t_top_k` (`we_core::air::pressure_at_height`).
pub fn pressure_at_height_hpa(
    p0_hpa: f64,
    h_m: f64,
    gravity_g: f64,
    t0_k: f64,
    lapse_k_m: f64,
    t_top_k: Option<f64>,
    r_dry: f64,
) -> f64 {
    we_core::air::pressure_at_height(p0_hpa, h_m, gravity_g * G0, t0_k, lapse_k_m, t_top_k, r_dry)
}

/// Temperature at which water saturates at pressure p (boiling or sublimation), K (48 bisections).
pub fn saturation_temp_k(p_hpa: f64) -> f64 {
    if p_hpa <= 0.0 {
        return 0.0;
    }
    let (mut lo, mut hi) = (-100.0_f64, 200.0_f64);
    if es_hpa(lo) >= p_hpa {
        return lo + 273.15;
    }
    if es_hpa(hi) <= p_hpa {
        return hi + 273.15;
    }
    for _ in 0..48 {
        let mid = 0.5 * (lo + hi);
        if es_hpa(mid) < p_hpa {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi) + 273.15
}

/// Coriolis parameter sign(rot) 2 Omega sin phi, 1/s; negative rotation flips it.
pub fn coriolis(lat_deg: f64, rotation_h: f64) -> f64 {
    let om = 2.0 * PI / (rotation_h.abs() * 3600.0);
    rotation_h.signum() * 2.0 * om * math::sin(math::to_rad(lat_deg))
}

/// Rossby deformation radius N H / |f|, km (N 0.01 1/s, H 1e4 m, |f| floored at 1e-7).
pub fn rossby_radius_km(lat_deg: f64, rotation_h: f64) -> f64 {
    0.01 * 1e4 / coriolis(lat_deg, rotation_h).abs().max(1e-7) / 1000.0
}

/// Beaufort number by sustained wind (strict below thresholds, m/s).
pub fn beaufort(ms: f64) -> u8 {
    const T: [f64; 12] = [
        0.5, 1.6, 3.4, 5.5, 8.0, 10.8, 13.9, 17.2, 20.8, 24.5, 28.5, 32.7,
    ];
    T.iter().position(|&x| ms < x).unwrap_or(12) as u8
}

/// Saffir-Simpson category by sustained wind (>=, m/s); 0 below hurricane strength.
pub fn saffir_simpson(ms: f64) -> u8 {
    const T: [f64; 5] = [33.0, 43.0, 50.0, 58.0, 70.0];
    T.iter().filter(|&&x| ms >= x).count() as u8
}

/// Atkinson-Holliday (1977) tropical-cyclone wind from the pressure deficit: 3.447 dp^0.644 m/s.
pub fn ah77_wind_ms(dp_hpa: f64) -> f64 {
    3.447 * math::powf(dp_hpa.max(0.0), 0.644)
}

/// Inverse of `ah77_wind_ms`.
pub fn ah77_deficit_hpa(v_ms: f64) -> f64 {
    math::powf(v_ms.max(0.0) / 3.447, 1.0 / 0.644)
}

/// Daily TOA insolation with a given solar constant (p4 3.1 library function).
pub fn insolation_toa(s: f64, lat_deg: f64, decl_rad: f64) -> f64 {
    crate::astro::daily_insolation_toa(s, math::to_rad(lat_deg), decl_rad)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ISA pressure at a height on Earth, hPa.
    fn isa_pressure_hpa(h_m: f64) -> f64 {
        pressure_at_height_hpa(1013.25, h_m, 1.0, 288.15, 0.0065, None, R_DRY)
    }

    #[test]
    fn p4_physics_values() {
        assert!((es_water_hpa(0.0) - 6.112).abs() < 0.01);
        assert!((es_water_hpa(20.0) - 23.37).abs() < 0.1);
        assert!((es_water_hpa(100.0) - 1013.25).abs() < 6.0);
        assert!((es_ice_hpa(-20.0) - 1.032).abs() < 0.01);
        let cc = es_hpa(16.0) / es_hpa(15.0) - 1.0;
        assert!(cc > 0.06 && cc < 0.075);
        for t in [-20.0, 0.0, 10.0, 25.0, 40.0] {
            assert!((dew_point_c(es_water_hpa(t)) - t).abs() < 1e-3, "{t}");
        }
        assert!((wet_bulb_c(20.0, 50.0) - 13.7).abs() < 0.15);
        assert!((wind_chill_c(-10.0, 20.0 / 3.6) - -17.9).abs() < 0.2);
        assert!(
            (heat_index_c(32.2, 70.0) - 40.6).abs() < 0.8,
            "{}",
            heat_index_c(32.2, 70.0)
        );
        assert!((isa_pressure_hpa(1000.0) - 898.7).abs() < 0.5);
        assert!((isa_pressure_hpa(5000.0) - 540.2).abs() < 1.0);
        assert!((coriolis(45.0, 23.9345) - 1.031e-4).abs() < 2e-7);
        let rr = rossby_radius_km(45.0, 23.9345);
        assert!(rr > 800.0 && rr < 1100.0);
        assert!(coriolis(45.0, -23.9345) < 0.0);
        assert_eq!(beaufort(25.0), 10);
        assert_eq!(saffir_simpson(33.0), 1);
        assert_eq!(saffir_simpson(71.0), 5);
        assert!((ah77_wind_ms(60.0) - 48.2).abs() < 1.0);
        assert!((ah77_deficit_hpa(ah77_wind_ms(37.0)) - 37.0).abs() < 1e-6);
        assert!(feels_like_c(48.7, 99.0, 1.0) < 70.71);
        assert!(feels_like_c(60.0, 90.0, 1.0) < 82.01);
        assert!(
            (saturation_temp_k(1013.25) - 373.15).abs() < 0.3,
            "{}",
            saturation_temp_k(1013.25)
        );
        assert!(
            (saturation_temp_k(6.0) - 272.93).abs() < 0.1,
            "{}",
            saturation_temp_k(6.0)
        );
    }

    #[test]
    fn feels_like_is_continuous() {
        for rh in [20.0, 50.0, 92.0, 100.0] {
            for w in [0.5, 8.0] {
                let mut t = 5.0;
                let mut prev = feels_like_c(t, rh, w);
                while t < 45.0 {
                    t += 0.05;
                    let v = feels_like_c(t, rh, w);
                    assert!((v - prev).abs() < 0.5, "rh {rh} w {w} t {t}");
                    prev = v;
                }
            }
        }
    }

    #[test]
    fn water_cools_the_air_it_goes_into() {
        let air = MoistAir {
            r_dry: 287.05,
            cp_j_kg_k: 1004.7,
        };
        let (p, e0) = (1000.0, 0.5 * es_hpa(38.0));
        assert!((e0 - 33.152).abs() < 0.05, "{e0}");
        let (t, e) = air.moisten(38.0, e0, p, 0.92, 1.0);
        assert!(
            (t - 29.68).abs() < 0.05 && (e - 38.34).abs() < 0.1,
            "{t} C, {e} hPa"
        );
        assert!((e / es_hpa(t) - 0.92).abs() < 1e-6);
        // What the vapour takes up is what the air loses.
        let taken = latent_j_kg(38.0) * (air.mixing(e, p) - air.mixing(e0, p));
        assert!(
            (taken - air.cp_j_kg_k * (38.0 - t)).abs() < 1e-3,
            "{taken} J/kg"
        );
        assert!((latent_j_kg(38.0) - 2.4113e6).abs() < 100.0);
        let (half_t, half_e) = air.moisten(38.0, e0, p, 0.92, 0.5);
        assert!(
            (half_t - 33.84).abs() < 0.05 && (half_e - 35.75).abs() < 0.1,
            "{half_t} C, {half_e} hPa"
        );
        assert!((wet_bulb_c(t, 92.0) - 28.6).abs() < 0.1);
        assert!((wet_bulb_c(38.0, 92.0) - 36.8).abs() < 0.1);
        // Moister air and a place without air stay as they are.
        let moist = 0.95 * es_hpa(20.0);
        assert_eq!(air.moisten(20.0, moist, p, 0.92, 1.0), (20.0, moist));
        assert_eq!(air.moisten(20.0, 0.0, 0.0, 0.92, 1.0), (20.0, 0.0));
        for tc in [-90.0, -5.0, 0.0, 60.0, 120.0, 400.0] {
            let (t, e) = air.moisten(tc, 0.1 * es_hpa(tc).min(0.5 * p), p, 0.92, 1.0);
            assert!(
                t.is_finite() && e.is_finite() && t <= tc && e <= 0.5 * p + 1e-9,
                "{tc}: {t} C, {e} hPa"
            );
        }
    }

    #[test]
    fn thunder_needs_unstable_air_and_rain() {
        let air = MoistAir {
            r_dry: 287.05,
            cp_j_kg_k: 1004.7,
        };
        let lapse = 0.0065 * 287.05 / 9.80665;
        let cape = |up: f64, day: f64, e: f64| {
            air.cape_j_kg(&air.lift(up, e, 1000.0), &air.lift(day, e, 1000.0), lapse)
        };
        for (up, day, e, want) in [
            (30.0, 25.0, 24.0, 1660.0),
            (20.0, 15.0, 14.0, 342.0),
            (5.0, 0.0, 6.0, 242.0),
        ] {
            let got = cape(up, day, e);
            assert!(
                (got / want - 1.0).abs() < 0.02,
                "{up} over {day} C: {got} J/kg, by hand {want}"
            );
        }
        let sea = cape(26.6, 26.0, 28.0);
        assert!(sea < 5.0, "sea {sea}");
        assert_eq!(air.lift(20.0, 14.0, 1000.0).len(), LIFT_STEPS + 1);
        // The numbers of the library's formula: 1000 J/kg and 10 mm/h.
        assert!((ground_flashes_km2_h(1000.0, 10.0, false) - 0.13).abs() < 1e-12);
        assert!((ground_flashes_km2_h(1000.0, 10.0, true) - 0.100_75).abs() < 1e-12);
        assert_eq!(ground_flashes_km2_h(100.0, 10.0, true), 0.0);
        // One flash within 8 km: 382.6 J/kg mm/h.
        assert!(!thunder_heard(ground_flashes_km2_h(1000.0, 0.38, false)));
        assert!(thunder_heard(ground_flashes_km2_h(1000.0, 0.39, false)));
    }
}
