//! Tsunami (p5 3.2).

use super::quake::{mean_slip_m, rupture_length_km};
use super::SECONDS_PER_YEAR;
use we_core::math::{exp, powf, sqrt};

/// Shore depth of Green's law, m.
pub const SHORE_DEPTH_M: f64 = 10.0;

/// Shallow-water wave speed sqrt(g h), m/s (about 713 km/h at 4000 m).
pub fn shallow_wave_speed(g: f64, depth_m: f64) -> f64 {
    sqrt(g * depth_m.max(0.0))
}
/// Travel time over d km, years; infinity if the speed is not positive.
pub fn tsunami_arrival_years(d_km: f64, deep_m: f64, g: f64) -> f64 {
    let v = shallow_wave_speed(g, deep_m);
    if !(v > 0.0) {
        return f64::INFINITY;
    }
    d_km * 1000.0 / v / SECONDS_PER_YEAR
}
/// Green's law amplification (max(deep, shore)/shore)^0.25.
pub fn green_factor(deep_m: f64, shore_m: f64) -> f64 {
    powf(deep_m.max(shore_m) / shore_m, 0.25)
}
/// Coast wave height of a megathrust tsunami, m: source 0.5 slip, cylindrical spreading from the
/// rupture half-length, e-fold damping over 15000 km, Green's law.
pub fn quake_tsunami_coast_m(mw: f64, d_km: f64, deep_m: f64) -> f64 {
    let source = 0.5 * mean_slip_m(mw);
    let l = rupture_length_km(mw);
    let r = d_km.max(l / 2.0);
    let spread = sqrt((l / 2.0) / r);
    let damping = exp(-r / 15000.0);
    source * green_factor(deep_m, SHORE_DEPTH_M) * spread * damping
}
/// Coast wave of an ocean impact, m: a0 = min(deep, 0.14 Dtc), 1/r decay from the crater rim, capped 300 m.
pub fn impact_tsunami_coast_m(transient_km: f64, d_km: f64, deep_m: f64) -> f64 {
    let a0 = deep_m.min(0.14 * transient_km * 1000.0);
    let rc = transient_km / 2.0;
    let r = d_km.max(rc);
    if !(r > 0.0) {
        return 0.0;
    }
    (a0 * (rc / r) * green_factor(deep_m, SHORE_DEPTH_M)).min(300.0)
}
/// How far inland a coast wave runs, km (1.5 m of wave for each km, at most 15 km).
pub fn tsunami_reach_km(wave_m: f64) -> f64 {
    (wave_m / 1.5).min(15.0)
}
/// Death share of a wave over a site: e = wave - max(elev, 0); 0 if e <= 0.5, else min(0.6, 0.015 e).
pub fn wave_death_share(wave_m: f64, elev_m: f64) -> f64 {
    let e = wave_m - elev_m.max(0.0);
    if e <= 0.5 {
        0.0
    } else {
        (0.015 * e).min(0.6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::G0;

    #[test]
    fn spec_ranges() {
        let kmh = shallow_wave_speed(G0, 4000.0) * 3.6;
        assert!((700.0..=720.0).contains(&kmh));
        assert!((green_factor(4000.0, 10.0) - powf(400.0, 0.25)).abs() < 1e-12);
        let w = quake_tsunami_coast_m(9.0, 100.0, 4000.0);
        assert!((10.0..=40.0).contains(&w), "{w}");
        let f = quake_tsunami_coast_m(9.0, 8000.0, 4000.0);
        assert!((0.5..=4.0).contains(&f), "{f}");
        let h = tsunami_arrival_years(16000.0, 4000.0, G0) * SECONDS_PER_YEAR / 3600.0;
        assert!((20.0..=25.0).contains(&h));
        assert!((tsunami_reach_km(20.0) - 40.0 / 3.0).abs() < 1e-12);
        assert_eq!(
            (tsunami_reach_km(0.0), tsunami_reach_km(300.0)),
            (0.0, 15.0)
        );
    }
}
