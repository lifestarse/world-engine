//! Shared astronomy (p4 8 "Shared astronomy" [NEW], ARCHITECTURE.md section 3 row 4): one module used by
//! the sky, the tides and the weather, so lighting and weather agree on where the sun is.
//!
//! Every transcendental goes through `we_core::math` (pure-Rust libm). No FMA.

use we_core::math::{self, PI, TAU};

/// Low half of 2 pi in double-double (TAU + TAU_LO = 2 pi to ~1e-32).
const TAU_LO: f64 = 2.449_293_598_294_706_4e-16;

/// sin(x)/x, with 1 - x^2/6 for |x| < 1e-5 (p4 3 notation).
pub fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-5 {
        1.0 - x * x / 6.0
    } else {
        math::sin(x) / x
    }
}

/// Clamp to [-1, 1] (for asin/acos arguments).
pub fn clamp1(x: f64) -> f64 {
    x.clamp(-1.0, 1.0)
}

/// IEEE-style remainder of x by y: the result is in [-|y|/2, |y|/2]. Built on the exact `%` (fmod).
pub fn remainder(x: f64, y: f64) -> f64 {
    let ay = y.abs();
    let mut r = x % ay;
    if r > 0.5 * ay {
        r -= ay;
    } else if r < -0.5 * ay {
        r += ay;
    }
    r
}

/// Python `x % y` for positive y: result in [0, y).
pub fn pymod(x: f64, y: f64) -> f64 {
    let r = x % y;
    if r < 0.0 {
        let s = r + y;
        if s >= y { 0.0 } else { s }
    } else {
        r
    }
}

/// Dekker split (no FMA).
fn split(a: f64) -> (f64, f64) {
    let c = 134_217_729.0 * a; // 2^27 + 1
    let hi = c - (c - a);
    (hi, a - hi)
}

/// Exact product a*b = p + e (Dekker 1971), no FMA.
pub fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    if !p.is_finite() {
        return (p, 0.0);
    }
    let (ah, al) = split(a);
    let (bh, bl) = split(b);
    let e = ((ah * bh - p) + ah * bl + al * bh) + al * bl;
    (p, e)
}

/// Turns up to which [`angle_mod`] keeps the phase: 2^53, further out not each of them has a number of its own.
const MAX_TURNS: f64 = 9_007_199_254_740_992.0;

/// `fmod(rate * t, 2 pi)` computed from the exact product and a double-double 2 pi.
/// p3 7.4 / 8 [NEW]: the plain product loses sub-second phase after ~1e13 s; this keeps it for
/// |rate * t| up to 2^53 turns. The sign follows the product, like C fmod.
pub fn angle_mod(rate: f64, t: f64) -> f64 {
    let (ph, pl) = two_prod(rate, t);
    if !ph.is_finite() {
        return ph % TAU;
    }
    if ph.abs() < TAU {
        return (ph + pl) % TAU;
    }
    let k = (ph / TAU).trunc();
    if k.abs() > MAX_TURNS {
        // The product itself is off by whole turns: what is left of the phase says nothing, but it is a phase.
        return ph % TAU;
    }
    let (a, ae) = two_prod(k, TAU);
    let mut r = (((ph - a) - ae) + pl) - k * TAU_LO;
    if ph > 0.0 {
        while r < 0.0 {
            r += TAU;
        }
        while r >= TAU {
            r -= TAU;
        }
    } else {
        while r > 0.0 {
            r -= TAU;
        }
        while r <= -TAU {
            r += TAU;
        }
    }
    r
}

/// Kepler's equation (p3 3.5): mean anomaly M -> (true anomaly, r/a). Newton, at most 12 steps.
pub fn kepler(m: f64, e: f64) -> (f64, f64) {
    let m = remainder(m, TAU);
    if e < 1e-10 {
        return (m, 1.0);
    }
    let mut ea = if e < 0.8 { m + e * math::sin(m) } else if m > 0.0 { PI } else { -PI };
    for _ in 0..12 {
        let d = (ea - e * math::sin(ea) - m) / (1.0 - e * math::cos(ea));
        ea -= d;
        if d.abs() < 1e-12 {
            break;
        }
    }
    let nu = 2.0 * math::atan2(math::sqrt(1.0 + e) * math::sin(ea / 2.0), math::sqrt(1.0 - e) * math::cos(ea / 2.0));
    (nu, 1.0 - e * math::cos(ea))
}

/// Mean anomaly from the true anomaly (inverse of `kepler`, used to pin the equinox).
pub fn mean_from_true(nu: f64, e: f64) -> f64 {
    if e < 1e-10 {
        return nu;
    }
    let ea = 2.0 * math::atan2(math::sqrt(1.0 - e) * math::sin(nu / 2.0), math::sqrt(1.0 + e) * math::cos(nu / 2.0));
    ea - e * math::sin(ea)
}

/// Solar declination from obliquity and solar longitude: asin(sin eps sin lambda) (p4 3.1).
pub fn declination(obliquity_rad: f64, solar_longitude_rad: f64) -> f64 {
    math::asin(clamp1(math::sin(obliquity_rad) * math::sin(solar_longitude_rad)))
}

/// Declination at a year fraction for a circular orbit, year fraction 0 = northern vernal equinox
/// (p4 3.1 `declination_rad`).
pub fn declination_at_year_fraction(obliquity_deg: f64, year_frac: f64) -> f64 {
    declination(math::to_rad(obliquity_deg), TAU * year_frac)
}

/// True solar longitude and r/a at a year fraction counted from the northern vernal equinox, for an
/// eccentric orbit with longitude of periapsis `varpi` (radians, measured from the vernal point).
/// [NEW] (p4 8): weather seasons that know eccentricity. e = 0 gives (2 pi frac, 1).
pub fn solar_longitude_at_year_fraction(year_frac: f64, e: f64, varpi_rad: f64) -> (f64, f64) {
    if e < 1e-10 {
        return (TAU * year_frac, 1.0);
    }
    // Mean anomaly at the equinox (true longitude 0 = true anomaly -varpi).
    let m_eq = mean_from_true(-varpi_rad, e);
    let (nu, ra) = kepler(m_eq + TAU * year_frac, e);
    (nu + varpi_rad, ra)
}

/// Sun elevation in degrees: asin(sin phi sin delta + cos phi cos delta cos H) (p4 3.1).
pub fn sun_elevation_deg(lat_deg: f64, decl_rad: f64, hour_angle_rad: f64) -> f64 {
    let p = math::to_rad(lat_deg);
    math::to_deg(math::asin(clamp1(
        math::sin(p) * math::sin(decl_rad) + math::cos(p) * math::cos(decl_rad) * math::cos(hour_angle_rad),
    )))
}

/// Range of sin(elevation) above the horizon over one day, 0..1 (p4 3.1 diurnal forcing).
pub fn diurnal_forcing(lat_deg: f64, decl_rad: f64) -> f64 {
    let p = math::to_rad(lat_deg);
    let noon = math::cos(p - decl_rad);
    let midnight = -math::cos(p + decl_rad);
    (noon.max(0.0) - midnight.max(0.0)).max(0.0)
}

/// Share of the day with the sun up: acos(clamp(-tan phi tan delta))/pi, phi clamped to +-1.5691 rad (p4 3.1).
pub fn day_fraction(lat_deg: f64, decl_rad: f64) -> f64 {
    let p = math::to_rad(lat_deg).clamp(-1.5691, 1.5691);
    math::acos(clamp1(-math::tan(p) * math::tan(decl_rad))) / PI
}

/// Daily-mean top-of-atmosphere insolation, W/m^2, for a normal flux `flux` (p3 3.6 classical branch,
/// p4 3.1): Q = F/pi (h0 sin phi sin delta + cos phi cos delta sin h0), floored at 0.
pub fn daily_insolation_toa(flux: f64, lat_rad: f64, decl_rad: f64) -> f64 {
    let cp = math::cos(lat_rad);
    let h0 = if cp.abs() > 1e-12 {
        math::acos(clamp1(-math::tan(lat_rad) * math::tan(decl_rad)))
    } else if lat_rad * decl_rad > 0.0 {
        PI
    } else {
        0.0
    };
    let q = flux / PI * (h0 * math::sin(lat_rad) * math::sin(decl_rad) + cp * math::cos(decl_rad) * math::sin(h0));
    q.max(0.0)
}

/// Relative air mass, Kasten & Young 1989 (Appl. Opt. 28:4735): 1/(sin h + 0.50572 (h + 6.07995)^-1.6364).
pub fn airmass(h_deg: f64) -> f64 {
    1.0 / (math::sin(math::to_rad(h_deg)) + 0.50572 * math::powf(h_deg + 6.07995, -1.6364))
}

/// Place on an orbit tilted by `incl` to a plane, `r` from its middle: `u` is the angle from the ascending node, `node` that of the
/// node (radians).
pub fn on_orbit(r: f64, u: f64, node: f64, incl: f64) -> [f64; 3] {
    let (so, co) = (math::sin(node), math::cos(node));
    let (su, cu) = (math::sin(u), math::cos(u));
    let (si, ci) = (math::sin(incl), math::cos(incl));
    [r * (co * cu - so * su * ci), r * (so * cu + co * su * ci), r * su * si]
}

/// Unit vector of (lat, lon) in degrees: (cos phi cos lambda, cos phi sin lambda, sin phi).
pub fn unit(lat_deg: f64, lon_deg: f64) -> [f64; 3] {
    let p = math::to_rad(lat_deg);
    let l = math::to_rad(lon_deg);
    [math::cos(p) * math::cos(l), math::cos(p) * math::sin(l), math::sin(p)]
}

pub fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn norm(a: [f64; 3]) -> f64 {
    math::sqrt(dot(a, a))
}

pub fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// Angle between two vectors, radians (0 for a zero vector).
pub fn angle_between(a: [f64; 3], b: [f64; 3]) -> f64 {
    let n = norm(a) * norm(b);
    if n <= 0.0 {
        return 0.0;
    }
    math::acos(clamp1(dot(a, b) / n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kepler_roundtrip_and_circle() {
        let (nu, ra) = kepler(1.0, 0.0);
        assert_eq!((nu, ra), (1.0, 1.0));
        for e in [0.0167, 0.2056, 0.5, 0.85] {
            for m in [-3.0, -1.0, 0.1, 2.0, 3.1] {
                let (nu, _) = kepler(m, e);
                let back = mean_from_true(nu, e);
                assert!((remainder(back - m, TAU)).abs() < 1e-9, "e {e} m {m}");
            }
        }
    }

    #[test]
    fn angle_mod_matches_fmod_small_and_is_stable_large() {
        for (r, t) in [(1.0, 5.0), (7.29e-5, 1e6), (-2.0, 3.3)] {
            let a = angle_mod(r, t);
            let b = (r * t) % TAU;
            assert!((a - b).abs() < 1e-12, "{r} {t}");
        }
        // Huge times: result stays inside the range and has the sign of the product.
        let a = angle_mod(7.292_115e-5, 3.0e16);
        assert!((0.0..TAU).contains(&a));
        let b = angle_mod(-7.292_115e-5, 3.0e16);
        assert!(b <= 0.0 && b > -TAU);
        assert!((a + b).abs() < 1e-12);
        // Past all counting it still ends, inside the same range.
        assert!((0.0..TAU).contains(&angle_mod(2.0e-7, 1e300)));
        assert!((0.0..TAU).contains(&-angle_mod(2.0e-7, -1e300)));
    }

    #[test]
    fn remainder_and_pymod() {
        assert!((remainder(7.0, TAU) - (7.0 - TAU)).abs() < 1e-15);
        assert!((remainder(-4.0, TAU) - (-4.0 + TAU)).abs() < 1e-15);
        assert_eq!(pymod(-1.0, 360.0), 359.0);
        assert_eq!(pymod(361.0, 360.0), 1.0);
    }

    #[test]
    fn p4_library_values() {
        let d = math::to_rad(23.44);
        // insolation(0, 0) = 1361/pi
        assert!((daily_insolation_toa(1361.0, 0.0, 0.0) - 1361.0 / PI).abs() < 0.1);
        // near pole at solstice ~ 1361 sin delta
        let q = daily_insolation_toa(1361.0, math::to_rad(89.9), d);
        assert!((q - 1361.0 * math::sin(d)).abs() < 3.0, "{q}");
        assert!((sun_elevation_deg(23.44, d, 0.0) - 90.0).abs() < 1e-6);
        assert!((day_fraction(60.0, d) * 24.0 - 18.5).abs() < 0.2);
        assert_eq!(day_fraction(75.0, d), 1.0);
        assert_eq!(diurnal_forcing(90.0, -d), 0.0);
        assert!((declination_at_year_fraction(23.44, 0.25) - d).abs() < 1e-12);
    }

    #[test]
    fn eccentric_longitude_starts_at_equinox() {
        let (l0, _) = solar_longitude_at_year_fraction(0.0, 0.0167, math::to_rad(283.0));
        assert!(remainder(l0, TAU).abs() < 1e-9);
        let (l1, _) = solar_longitude_at_year_fraction(0.5, 0.0, 0.0);
        assert!((l1 - PI).abs() < 1e-12);
    }
}
