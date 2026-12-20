//! p3 3.9 bay checks (spec p3-clock-tides.md 3.9 "Checks", ported from test_clock_tides.py BayAndLimits)
//! and the DECISIONS.md item 18 formula check: the Fundy-shaped bay gain 2.4396 is the value of the bay
//! formula at g = 9.81 m/s^2 and Earth's M2 frequency; a generated system uses its own g and omega.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use we_core::id::WorldSeed;
use we_core::math::{self, PI};
use we_core::rng::Stream;
use we_sky::system::{build_system, earth_spec};
use we_sky::tides::*;

/// The Fundy-shaped bay of p3 3.9 and test_clock_tides.py (FUNDY).
const FUNDY: Bay = Bay { length_km: 300.0, mouth_width_km: 90.0, head_width_km: 8.0, mouth_depth_m: 110.0, head_depth_m: 22.0 };

/// Earth's M2 frequency, rad/s (period 12.4206012 h).
fn earth_m2() -> f64 {
    2.0 * PI / (12.420_601_2 * 3600.0)
}

fn gain(omega: f64, bay: &Bay, g: f64, mouth: f64) -> f64 {
    bay_response(omega, bay, g, mouth).unwrap().abs()
}

#[test]
fn fundy_shaped_bay_gain_is_the_decisions_18_formula_value() {
    // DECISIONS.md 18: g = 9.81 and Earth M2, mouth amplitude 1 m -> 2.4396 (relative 1e-4).
    let v = gain(earth_m2(), &FUNDY, 9.81, 1.0);
    assert!((v / 2.4396 - 1.0).abs() < 1e-4, "Fundy-shaped bay gain {v}");
}

#[test]
fn uniform_frictionless_channel_gain_is_one_over_cos_kl() {
    // p3 3.9: a uniform channel without friction has head/mouth = 1/cos(kL), k = omega/sqrt(g h). A tiny
    // mouth amplitude keeps the linearized friction at its 1e-6 1/s floor (r/omega ~ 1e-2 at these omegas);
    // the remaining error grows with kL and is below 7e-5 at kL = 1.2.
    let (l_km, h, g) = (200.0, 40.0, 9.81);
    let bay = Bay { length_km: l_km, mouth_width_km: 50.0, head_width_km: 50.0, mouth_depth_m: h, head_depth_m: h };
    let c = math::sqrt(g * h);
    for kl in [0.2, 0.5, PI / 4.0, 1.0, 1.2] {
        let omega = kl * c / (l_km * 1000.0);
        let want = 1.0 / math::cos(kl);
        let got = gain(omega, &bay, g, 1e-3);
        assert!((got / want - 1.0).abs() < 2e-4, "kL {kl}: gain {got}, 1/cos(kL) {want}");
    }
    // The python check: half the quarter-wave frequency (kL = pi/4) at mouth 0.05 m.
    let w0 = PI * c / (2.0 * l_km * 1000.0);
    let below = gain(0.5 * w0, &bay, g, 0.05);
    assert!((below - 1.0 / math::cos(PI / 4.0)).abs() < 0.05, "{below}");
}

#[test]
fn quarter_wave_resonance_peaks_at_pi_sqrt_gh_over_2l() {
    // p3 3.9: quarter-wave resonance at omega = pi sqrt(g h) / (2 L).
    let (l_km, h, g) = (200.0, 40.0, 9.81);
    let bay = Bay { length_km: l_km, mouth_width_km: 50.0, head_width_km: 50.0, mouth_depth_m: h, head_depth_m: h };
    let w0 = PI * math::sqrt(g * h) / (2.0 * l_km * 1000.0);
    let at = gain(w0, &bay, g, 0.05);
    let below = gain(0.5 * w0, &bay, g, 0.05);
    assert!(at > below, "at {at}, below {below}");
    // The peak of a fine scan over 0.6..1.4 w0 (step 0.001 w0) lies within 0.5 % of w0 (friction moves it
    // slightly below).
    let n = 801;
    let (mut best_w, mut best) = (0.0, 0.0);
    for i in 0..n {
        let w = w0 * (0.6 + 0.8 * i as f64 / (n - 1) as f64);
        let v = gain(w, &bay, g, 0.05);
        if v > best {
            best = v;
            best_w = w;
        }
    }
    assert!((best_w / w0 - 1.0).abs() < 0.005, "peak at {} w0 (gain {best})", best_w / w0);
    assert!(best > 5.0 * below, "resonant gain {best}");
}

#[test]
fn mean_fundy_gain_is_of_the_right_order() {
    // p3 3.9: mean Fundy (270 km, 100 km wide, 75 m deep) at M2 with mouth amplitude 1.5 m: gain in (2.5, 8).
    let mean_fundy = Bay { length_km: 270.0, mouth_width_km: 100.0, head_width_km: 100.0, mouth_depth_m: 75.0, head_depth_m: 75.0 };
    let omega = 2.0 * PI / (12.42 * 3600.0);
    let v = gain(omega, &mean_fundy, 9.81, 1.5);
    assert!(v > 2.5 && v < 8.0, "mean Fundy gain {v}");
}

#[test]
fn larger_forcing_gives_lower_gain() {
    // p3 3.9: friction grows with the current, so a larger mouth amplitude gives a lower gain.
    let w = earth_m2();
    let gains: Vec<f64> = [0.1, 0.5, 1.0, 2.0, 4.0, 10.0].iter().map(|&a| gain(w, &FUNDY, 9.81, a)).collect();
    for p in gains.windows(2) {
        assert!(p[1] < p[0], "{gains:?}");
    }
}

#[test]
fn coast_response_uses_the_planet_gravity_and_its_own_m2() {
    // DECISIONS.md 18: in a generated system the bay gain is whatever its own g and omega give; the test
    // calls the same formula with those values instead of copying a number.
    let sys = build_system(&earth_spec(), Stream::root(WorldSeed(1))).unwrap();
    let g = sys.planet.gravity;
    assert!((g - 9.81).abs() > 1e-3, "the test system must not have the rounded g: {g}");
    let c = coast_response(&sys, &CoastPoint { lat: 45.0, lon: -66.0, bay: Some(FUNDY), ..CoastPoint::default() }).unwrap();
    let moon = c.forcers.iter().find(|f| f.body == BodyRef::Moon(0)).unwrap();
    let m2 = 2.0 * moon.omega;
    assert!((m2 / earth_m2() - 1.0).abs() < 1e-3, "system M2 {m2} rad/s");
    let p = &c.point;
    let outer = basin_response(m2, p.basin_width_km * 1000.0, p.ocean_depth_m, g).abs()
        * sys.planet.love_gamma
        * shelf_transmission(p.ocean_depth_m, p.shelf_depth_m);
    let bay = bay_response(m2, &FUNDY, g, c.mouth_amp_m).unwrap().abs();
    assert!((moon.gain_2 / (outer * bay) - 1.0).abs() < 1e-12, "gain_2 {} vs {}", moon.gain_2, outer * bay);
    // The Fundy-shaped bay at the system's own g and M2 (about 2.436), against the formula value at 9.81.
    let own = gain(m2, &FUNDY, g, 1.0);
    let rounded = gain(earth_m2(), &FUNDY, 9.81, 1.0);
    assert!(own > 2.40 && own < 2.47, "own-g gain {own}");
    assert!((own - rounded).abs() > 1e-4 * rounded, "own g {own} vs rounded g {rounded}");
}
