//! Skies with the two suns of a pair of stars.

use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::light::{lux_outdoor, sky_view};
use we_sky::sky::{suns, suns_at};
use we_sky::system::{build_system, earth_spec, system_from_json, system_to_json, CompanionSpec, PlanetSystem, SystemSpec};

fn pair(near: bool, separation_au: f64) -> SystemSpec {
    let mut s = earth_spec();
    s.star.mass_sun = Some(if near { 1.6 } else { 0.9 });
    s.star.luminosity_sun = Some(0.8);
    s.companion = Some(CompanionSpec {
        mass_sun: 0.7,
        luminosity_sun: 0.2,
        radius_sun: 0.7,
        separation_au,
        eccentricity: 0.2,
        near,
        tilt_deg: None,
    });
    s
}

fn built(s: &SystemSpec) -> PlanetSystem {
    build_system(s, Stream::root(WorldSeed(7))).unwrap()
}

#[test]
fn two_suns_give_the_light_one_was_given() {
    for (near, separation) in [(true, 0.2), (false, 12.0)] {
        let sys = built(&pair(near, separation));
        let span = if near { 200.0 * sys.orbit.period_s } else { sys.companion.as_ref().unwrap().period_s };
        let n = 100_000;
        let sum: f64 = (0..n)
            .map(|i| {
                let (a, b) = suns(&sys, (f64::from(i) + 0.5) / f64::from(n) * span);
                a.flux_w_m2() + b.unwrap().flux_w_m2()
            })
            .sum();
        let e = sys.orbit.e;
        let given = sys.mean_flux_w_m2() / (1.0 - e * e).sqrt();
        assert!((sum / f64::from(n) / given - 1.0).abs() < 1e-3, "near {near}: {}", sum / f64::from(n) / given);
    }
}

#[test]
fn each_sun_has_its_own_place_and_both_give_light() {
    let sys = built(&pair(false, 12.0));
    let mut alone = [false; 2];
    for i in 0..4000 {
        let t = f64::from(i) * 7919.0;
        let (a, b) = suns_at(&sys, 40.0, 0.0, t).unwrap();
        let b = b.unwrap();
        alone[0] |= a.altitude_deg > 0.0 && b.altitude_deg < 0.0;
        alone[1] |= a.altitude_deg < 0.0 && b.altitude_deg > 0.0;
        let view = sky_view(&sys, 40.0, 0.0, t).unwrap();
        let mut first = view.clone();
        first.second_sun = None;
        first.moons_by_second.clear();
        assert!(lux_outdoor(&view, 0.0, false).unwrap() >= lux_outdoor(&first, 0.0, false).unwrap());
    }
    assert_eq!(alone, [true; 2]);
}

#[test]
fn a_planet_that_would_cross_a_star_is_refused() {
    assert!(build_system(&pair(true, 1.9), Stream::root(WorldSeed(7))).is_err());
    assert!(build_system(&pair(false, 1.2), Stream::root(WorldSeed(7))).is_err());
}

#[test]
fn a_pair_is_saved_whole_and_one_star_leaves_no_trace() {
    let sys = built(&pair(true, 0.2));
    assert_eq!(system_from_json(&system_to_json(&sys)).unwrap(), sys);
    assert!(!system_to_json(&built(&earth_spec())).contains("companion"));
}
