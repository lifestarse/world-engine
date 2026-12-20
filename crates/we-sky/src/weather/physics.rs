//! Pure atmospheric physics (p4 3.1). No allocation; re-exported for bodies, hydrology and the sky.
//! The astronomical helpers (declination, elevation, insolation) live in `crate::astro` and are
//! re-exported here so weather and lighting share one implementation.

pub use crate::astro::{
    day_fraction, declination_at_year_fraction as declination_rad, diurnal_forcing, sun_elevation_deg,
};
use we_core::math::{self, PI};

/// Standard gravity, m/s^2.
pub const G0: f64 = 9.806_65;
/// Specific gas constant of dry air, J/(kg K).
pub const R_DRY: f64 = 287.05;
/// Earth's sidereal rotation rate, rad/s.
pub const OMEGA_EARTH: f64 = 7.2921e-5;
/// Solar constant, W/m^2 (Kopp & Lean 2011).
pub const SOLAR_CONSTANT: f64 = 1361.0;
/// Water triple-point vapour pressure, hPa.
pub const TRIPLE_HPA: f64 = 6.112;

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
    let tw = tc * math::atan(0.151_977 * math::sqrt(rh + 8.313_659)) + math::atan(tc + rh) - math::atan(rh - 1.676_331)
        + 0.003_918_38 * math::powf(rh, 1.5) * math::atan(0.023_101 * rh)
        - 4.686_035;
    tw.min(tc)
}

/// \[NEW\] Vapour pressure air of (tc, e) tends to near rain, hPa: `rh` (0..1) of saturation at tc,
/// but at most the saturation vapour pressure at the drops' temperature, the air's wet bulb
/// (evaporating rain cannot hold the air above saturation at its own temperature). Never below e.
pub fn rain_vapor_target_hpa(tc: f64, e_hpa: f64, rh: f64) -> f64 {
    let es = es_hpa(tc);
    let rh0 = 100.0 * (e_hpa / es.max(1e-9)).clamp(0.0, 1.0);
    let cap = es_hpa(wet_bulb_c(tc, rh0));
    (rh * es).min(cap).max(e_hpa)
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
    let mut hi = -42.379 + 2.049_015_23 * f + 10.143_331_27 * r - 0.224_755_41 * f * r - 6.837_83e-3 * f * f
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

/// Barometric pressure at height (ISA by default: T0 288.15 K, lapse 0.0065 K/m), hPa; isothermal
/// above the level where the temperature reaches `t_top_k`.
pub fn pressure_at_height_hpa(p0_hpa: f64, h_m: f64, gravity_g: f64, t0_k: f64, lapse_k_m: f64, t_top_k: Option<f64>) -> f64 {
    let g = G0 * gravity_g;
    if lapse_k_m <= 1e-6 {
        return p0_hpa * math::exp(-g * h_m / (R_DRY * t0_k));
    }
    let ex = g / (R_DRY * lapse_k_m);
    if let Some(tt) = t_top_k {
        if t0_k - lapse_k_m * h_m < tt {
            let h_top = (t0_k - tt) / lapse_k_m;
            return p0_hpa * math::powf(tt / t0_k, ex) * math::exp(-g * (h_m - h_top) / (R_DRY * tt));
        }
    }
    p0_hpa * math::powf((1.0 - lapse_k_m * h_m / t0_k).max(0.01), ex)
}

/// ISA pressure at a height on Earth, hPa.
pub fn isa_pressure_hpa(h_m: f64) -> f64 {
    pressure_at_height_hpa(1013.25, h_m, 1.0, 288.15, 0.0065, None)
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
    const T: [f64; 12] = [0.5, 1.6, 3.4, 5.5, 8.0, 10.8, 13.9, 17.2, 20.8, 24.5, 28.5, 32.7];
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

    #[test]
    fn rain_moistens_hot_air_only_to_the_drops_saturation() {
        // 38 C at 50 % RH: the old rule went to 92 % (wet bulb ~37 C); now the cap is es(wet bulb).
        let tc = 38.0;
        let e = 0.5 * es_hpa(tc);
        let t = rain_vapor_target_hpa(tc, e, 0.92);
        let tw0 = wet_bulb_c(tc, 50.0);
        assert!((t - es_hpa(tw0)).abs() < 1e-9 && t > e, "{t}");
        let rh = 100.0 * t / es_hpa(tc);
        assert!(rh < 70.0 && wet_bulb_c(tc, rh) < 33.0, "rh {rh} tw {}", wet_bulb_c(tc, rh));
        // Cool moist air is barely limited (its wet bulb is close to its temperature).
        let cool = rain_vapor_target_hpa(5.0, 0.85 * es_hpa(5.0), 0.92) / es_hpa(5.0);
        assert!((0.88..=0.92).contains(&cool), "{cool}");
        // Already moister air is not dried.
        assert_eq!(rain_vapor_target_hpa(20.0, 0.97 * es_hpa(20.0), 0.92), 0.97 * es_hpa(20.0));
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
        assert!((heat_index_c(32.2, 70.0) - 40.6).abs() < 0.8, "{}", heat_index_c(32.2, 70.0));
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
        assert!((saturation_temp_k(1013.25) - 373.15).abs() < 0.3, "{}", saturation_temp_k(1013.25));
        assert!((saturation_temp_k(6.0) - 272.93).abs() < 0.1, "{}", saturation_temp_k(6.0));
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
}
