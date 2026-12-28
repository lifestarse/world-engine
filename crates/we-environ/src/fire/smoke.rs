//! Smoke and carbon monoxide (s09 3.17, `smoke_ray.py`): yields (Tewarson, SFPE), visibility (Jin 1978),
//! FED (ISO 13571, Purser), Gaussian ground plume (Briggs 1973 rural class D; Turner 1970), smoke along a ray.

use serde::{Deserialize, Serialize};
use we_contracts::env::SmokeAt;
use we_core::math;
use we_core::units::{R_GAS, ZERO_CELSIUS_K};

/// Soot yield, g/g (Tewarson, SFPE).
pub const SMOKE_YIELD: f64 = 0.015;
/// CO yield, g/g (Tewarson, SFPE).
pub const CO_YIELD: f64 = 0.004;
/// Visibility constant of light-reflecting signs (Jin 1978).
pub const VISIBILITY_K: f64 = 3.0;
/// Specific extinction of flaming smoke, m2/g (Mulholland & Croarkin 2000: 8.7 +- 1.1).
pub const SIGMA_EXT_M2_G: f64 = 8.7;
/// FED of CO: ppm-min dose per unit (ISO 13571, Purser).
pub const FED_CO_PPM_MIN: f64 = 35_000.0;
/// Plume wind floor, m/s (Turner 1970).
pub const MIN_PLUME_WIND: f64 = 1.0;
/// Smell threshold, g/m3 (EPA PM2.5 daily norm 35 ug/m3 as proxy).
pub const SMELL_G_M3: f64 = 35e-6;
/// CO molar mass, g/mol.
pub const CO_G_MOL: f64 = 28.01;

/// Visibility through smoke, m: 3 / (sigma C); None (unlimited) without smoke.
pub fn visibility_m(c_g_m3: f64) -> Option<f64> {
    if c_g_m3 > 0.0 {
        Some(VISIBILITY_K / (SIGMA_EXT_M2_G * c_g_m3))
    } else {
        None
    }
}

/// CO concentration in ppm (by volume) from g/m3 in air of this temperature and pressure: C / 28.01 (R T / p) 1e6.
/// 0 without air (a pressure or temperature that is not above 0): there is no share of nothing.
pub fn co_ppm(c_co_g_m3: f64, air_c: f64, pressure_hpa: f64) -> f64 {
    let t = air_c + ZERO_CELSIUS_K;
    if !(t > 0.0 && pressure_hpa > 0.0) {
        return 0.0;
    }
    c_co_g_m3.max(0.0) / CO_G_MOL * (R_GAS * t / (pressure_hpa * 100.0)) * 1e6
}

/// FED accrued per minute at a CO level: ppm / 35000.
pub fn fed_rate_per_min(ppm: f64) -> f64 {
    ppm.max(0.0) / FED_CO_PPM_MIN
}

/// Whether smoke is smelled.
pub fn smelled(c_g_m3: f64) -> bool {
    c_g_m3 >= SMELL_G_M3
}

/// Briggs 1973 rural class D: sigma_y = 0.08 x (1 + 0.0001 x)^-0.5, sigma_z = 0.06 x (1 + 0.0015 x)^-0.5.
pub fn briggs_sigmas(x_m: f64) -> (f64, f64) {
    (0.08 * x_m / math::sqrt(1.0 + 0.0001 * x_m), 0.06 * x_m / math::sqrt(1.0 + 0.0015 * x_m))
}

/// Ground-level plume concentration of a ground source Q (g/s) at (downwind x, crosswind y), g/m3:
/// Q exp(-y^2 / 2 sigma_y^2) / (pi sigma_y sigma_z u), u = max(1, wind). Zero upwind.
pub fn plume_g_m3(q_g_s: f64, x_m: f64, y_m: f64, wind_ms: f64) -> f64 {
    if !(x_m > 0.0 && q_g_s > 0.0) {
        return 0.0;
    }
    let (sy, sz) = briggs_sigmas(x_m);
    let u = wind_ms.max(MIN_PLUME_WIND);
    q_g_s * math::exp(-y_m * y_m / (2.0 * sy * sy)) / (math::PI * sy * sz * u)
}

/// Math angle (deg from +x, counter-clockwise) of the direction the wind blows TO: (270 - from) mod 360.
pub fn wind_to_deg(from_deg: f64) -> f64 {
    math::wrap_deg(270.0 - from_deg)
}

/// (downwind, crosswind) coordinates of a point relative to a source (x east, y north, metres).
pub fn plume_xy(src: (f64, f64), p: (f64, f64), wind_from_deg: f64) -> (f64, f64) {
    let a = math::to_rad(wind_to_deg(wind_from_deg));
    let (dx, dy) = (p.0 - src.0, p.1 - src.1);
    (dx * math::cos(a) + dy * math::sin(a), -dx * math::sin(a) + dy * math::cos(a))
}

/// A smoke source: position, soot and CO emission (g/s) and flame length (m).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plume {
    pub xy: (f64, f64),
    pub soot_g_s: f64,
    pub co_g_s: f64,
    /// Inside the flame (downwind distance below this) the plume is not counted.
    pub flame_m: f64,
}

impl Plume {
    /// From a burn rate (kg/s of fuel).
    pub fn of_burn(xy: (f64, f64), burn_kg_s: f64, flame_m: f64) -> Plume {
        Plume { xy, soot_g_s: burn_kg_s * 1000.0 * SMOKE_YIELD, co_g_s: burn_kg_s * 1000.0 * CO_YIELD, flame_m }
    }
    fn at(&self, p: (f64, f64), wind_from: f64, wind_ms: f64) -> (f64, f64) {
        let (x, y) = plume_xy(self.xy, p, wind_from);
        if x <= self.flame_m {
            return (0.0, 0.0);
        }
        (plume_g_m3(self.soot_g_s, x, y, wind_ms), plume_g_m3(self.co_g_s, x, y, wind_ms))
    }
}

/// (soot, CO) at a point from several plumes, g/m3 (summed in input order).
fn plumes_at(plumes: &[Plume], p: (f64, f64), wind_ms: f64, wind_from_deg: f64) -> (f64, f64) {
    let (mut s, mut c) = (0.0, 0.0);
    for pl in plumes {
        let (a, b) = pl.at(p, wind_from_deg, wind_ms);
        s += a;
        c += b;
    }
    (s, c)
}

/// Smoke at a point from several plumes, in air of 'air_c' and 'pressure_hpa'.
pub fn smoke_at(plumes: &[Plume], p: (f64, f64), wind_ms: f64, wind_from_deg: f64, air_c: f64, pressure_hpa: f64) -> SmokeAt {
    let (s, c) = plumes_at(plumes, p, wind_ms, wind_from_deg);
    SmokeAt { g_m3: s, co_ppm: Some(co_ppm(c, air_c, pressure_hpa)) }
}

/// Smoke in a room, well mixed: burnt mass times yields over the volume -> (soot g/m3, CO ppm).
pub fn smoke_in_room(burnt_kg: f64, volume_m3: f64, air_c: f64, pressure_hpa: f64) -> SmokeAt {
    if !(volume_m3 > 0.0) {
        return SmokeAt { g_m3: 0.0, co_ppm: None };
    }
    let g = burnt_kg.max(0.0) * 1000.0;
    SmokeAt { g_m3: g * SMOKE_YIELD / volume_m3, co_ppm: Some(co_ppm(g * CO_YIELD / volume_m3, air_c, pressure_hpa)) }
}

const GL5: [(f64, f64); 5] = [
    (-0.906_179_845_938_664, 0.236_926_885_056_189),
    (-0.538_469_310_105_683, 0.478_628_670_499_366),
    (0.0, 0.568_888_888_888_889),
    (0.538_469_310_105_683, 0.478_628_670_499_366),
    (0.906_179_845_938_664, 0.236_926_885_056_189),
];

/// Mean soot concentration along a sight line a -> b, g/m3: (1/L) integral C dl, 5-point Gauss-Legendre per
/// sub-interval. Cuts at distances flame 2^n from each fire along the line, where the line crosses the plume
/// axis and the k sigma_y rays (k in 0, 0.5, ..., 3, 4, 5, 6, 8); an endpoint at a fire skips that plume.
pub fn mean_smoke_on_ray(a: (f64, f64), b: (f64, f64), plumes: &[Plume], wind_ms: f64, wind_from_deg: f64) -> f64 {
    let l = math::hypot(b.0 - a.0, b.1 - a.1);
    if !(l > 0.0) {
        return plumes_at(plumes, a, wind_ms, wind_from_deg).0;
    }
    let pt = |s: f64| (a.0 + (b.0 - a.0) * s / l, a.1 + (b.1 - a.1) * s / l);
    let ks = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0];
    let mut total = 0.0;
    for pl in plumes {
        let at_end = |p: (f64, f64)| math::hypot(p.0 - pl.xy.0, p.1 - pl.xy.1) < 1e-9;
        if at_end(a) || at_end(b) {
            continue;
        }
        let mut cuts = vec![0.0, l];
        // distances flame 2^n from the fire (projected onto the line)
        let (ux, uy) = ((b.0 - a.0) / l, (b.1 - a.1) / l);
        let s0 = (pl.xy.0 - a.0) * ux + (pl.xy.1 - a.1) * uy;
        let mut d = pl.flame_m.max(0.5);
        while d < 2.0 * l + 1.0 {
            for s in [s0 - d, s0 + d] {
                if s > 0.0 && s < l {
                    cuts.push(s);
                }
            }
            d *= 2.0;
        }
        // crossings of y = +-k sigma_y(x) found on a fine pre-grid and refined by bisection
        let f = |s: f64, k: f64| {
            let (x, y) = plume_xy(pl.xy, pt(s), wind_from_deg);
            let sy = if x > 0.0 { briggs_sigmas(x).0 } else { 0.0 };
            // k = 0 is the plume axis itself: the signed crosswind coordinate changes sign there
            (if k == 0.0 { y } else { y.abs() - k * sy }, x)
        };
        let n = 64;
        for &k in &ks {
            let mut prev = f(0.0, k).0;
            for i in 1..=n {
                let s = l * i as f64 / n as f64;
                let cur = f(s, k).0;
                if prev.signum() != cur.signum() {
                    let r = math::bisect(|z| f(z, k).0, l * (i - 1) as f64 / n as f64, s, 40);
                    if r > 0.0 && r < l {
                        cuts.push(r);
                    }
                }
                prev = cur;
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
        for w in cuts.windows(2) {
            let (s1, s2) = (w[0], w[1]);
            let (m, h) = ((s1 + s2) / 2.0, (s2 - s1) / 2.0);
            for (xi, wi) in GL5 {
                total += wi * h * pl.at(pt(m + h * xi), wind_from_deg, wind_ms).0;
            }
        }
    }
    total / l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert!((visibility_m(0.1).unwrap() - 3.0 / 0.87).abs() < 1e-12);
        assert_eq!(visibility_m(0.0), None);
        // 24.465 L/mol at 25 C and 1013.25 hPa; twice the share at half the pressure, more in warm air
        let ppm = co_ppm(1e-3, 25.0, 1013.25);
        assert!((ppm - 24.465 / 28.01).abs() < 1e-4, "{ppm}");
        assert!((co_ppm(1e-3, 25.0, 506.625) - 2.0 * ppm).abs() < 1e-12);
        assert!(co_ppm(1e-3, 50.0, 1013.25) > ppm);
        assert_eq!(co_ppm(1e-3, 25.0, 0.0), 0.0);
        assert!((fed_rate_per_min(3500.0) - 0.1).abs() < 1e-12);
        assert_eq!(wind_to_deg(90.0), 180.0, "wind from the east blows to the west");
        let (x, y) = plume_xy((0.0, 0.0), (-10.0, 0.0), 90.0);
        assert!((x - 10.0).abs() < 1e-9 && y.abs() < 1e-9);
        assert_eq!(plume_g_m3(1.0, -5.0, 0.0, 3.0), 0.0);
        assert!(plume_g_m3(1.0, 50.0, 0.0, 3.0) > plume_g_m3(1.0, 50.0, 20.0, 3.0));
        let r = smoke_in_room(1.0, 50.0, 20.0, 1013.25);
        assert!((r.g_m3 - 15.0 / 50.0).abs() < 1e-12);
    }

    #[test]
    fn ray_mean_matches_dense_sum() {
        let pl = vec![Plume::of_burn((0.0, 0.0), 0.01, 1.0)];
        let (a, b) = ((30.0, -40.0), (30.0, 40.0));
        // wind from the west: plume goes east, across the vertical line x = 30
        let m = mean_smoke_on_ray(a, b, &pl, 2.0, 270.0);
        let n = 20_000;
        let mut s = 0.0;
        for i in 0..n {
            let t = (i as f64 + 0.5) / n as f64;
            s += smoke_at(&pl, (30.0, -40.0 + 80.0 * t), 2.0, 270.0, 15.0, 1013.25).g_m3;
        }
        let dense = s / n as f64;
        assert!((m - dense).abs() / dense < 1e-3, "{m} {dense}");
        assert_eq!(mean_smoke_on_ray((0.0, 0.0), (10.0, 0.0), &pl, 2.0, 270.0), 0.0, "endpoint at the fire");
    }
}
