//! [NEW] p3 8 performance items: batch tides over many coast cells and Brent extrema search.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::sky::*;
use we_sky::system::*;
use we_sky::tides::*;

fn earth() -> PlanetSystem {
    build_system(&earth_spec(), Stream::root(WorldSeed(1))).unwrap()
}

const DAY: f64 = 86_400.0;

fn coasts(sys: &PlanetSystem) -> Vec<CoastResponse> {
    let mut out = Vec::new();
    for i in 0..40 {
        let lat = -80.0 + 4.0 * i as f64;
        let lon = -170.0 + 8.5 * i as f64;
        out.push(coast_response(sys, &CoastPoint { lat, lon, ..Default::default() }).unwrap());
    }
    let bay = Bay { length_km: 250.0, mouth_width_km: 80.0, head_width_km: 5.0, mouth_depth_m: 100.0, head_depth_m: 10.0 };
    out.push(coast_response(sys, &CoastPoint { lat: 45.0, lon: -66.0, bay: Some(bay), ..Default::default() }).unwrap());
    out
}

#[test]
fn batch_equals_per_coast_exactly() {
    let sys = earth();
    let cs = coasts(&sys);
    for k in 0..30 {
        let t = -5.0 * DAY + k as f64 * 7_777.7;
        let batch = heights_batch(&sys, &cs, t).unwrap();
        assert_eq!(batch.len(), cs.len());
        for (c, z) in cs.iter().zip(&batch) {
            assert_eq!(z.to_bits(), height_m(&sys, c, t).to_bits(), "t={t}");
            assert!(z.abs() <= c.cap_m);
        }
    }
    assert!(heights_batch(&sys, &[], 0.0).unwrap().is_empty());
    assert!(heights_batch(&sys, &cs, f64::NAN).is_err());
    assert!(heights_batch(&sys, &cs, f64::INFINITY).is_err());
}

#[test]
fn series_equals_height_and_rejects_bad_times() {
    let sys = earth();
    let c = &coasts(&sys)[10];
    let ts: Vec<f64> = (0..100).map(|i| i as f64 * 1800.0).collect();
    let s = heights_series(&sys, c, &ts).unwrap();
    for (t, z) in ts.iter().zip(&s) {
        assert_eq!(*z, height_m(&sys, c, *t));
    }
    assert!(heights_series(&sys, c, &[0.0, f64::NAN]).is_err());
}

#[test]
fn brent_extrema_are_true_turning_points() {
    let sys = earth();
    for c in coasts(&sys).iter().step_by(5) {
        let ex = tide_extrema(&sys, c, 0.0, 15.0 * DAY).unwrap();
        assert!(ex.len() >= 20, "semidiurnal coast gives ~2 highs a day: {}", ex.len());
        for e in &ex {
            assert_eq!(e.height_m, height_m(&sys, c, e.t_s));
            // A turning point: higher (lower) than 5 minutes either side.
            let before = height_m(&sys, c, e.t_s - 300.0);
            let after = height_m(&sys, c, e.t_s + 300.0);
            match e.kind {
                WaterKind::High => assert!(e.height_m >= before && e.height_m >= after, "{e:?}"),
                WaterKind::Low => assert!(e.height_m <= before && e.height_m <= after, "{e:?}"),
            }
            // And flat there: the slope at the found time is tiny next to the 5-minute slope scale.
            let slope = (height_m(&sys, c, e.t_s + 1.0) - height_m(&sys, c, e.t_s - 1.0)) / 2.0;
            let scale = ((after - before).abs() + (before - e.height_m).abs()) / 300.0 + 1e-9;
            assert!(slope.abs() <= 0.2 * scale + 1e-7, "slope {slope} scale {scale}");
        }
        for w in ex.windows(2) {
            assert!(w[0].t_s < w[1].t_s);
        }
        // Deterministic.
        assert_eq!(ex, tide_extrema(&sys, c, 0.0, 15.0 * DAY).unwrap());
    }
}

#[test]
fn eclipses_still_found_and_deterministic() {
    let sys = earth();
    let year = 365.25 * DAY;
    let a = eclipses_between(&sys, 0.0, 2.0 * year).unwrap();
    let b = eclipses_between(&sys, 0.0, 2.0 * year).unwrap();
    assert_eq!(a, b);
    // Earth-like: 2 to 7 eclipses of each sort a year, at least 4 in total.
    assert!(a.len() >= 8 && a.len() <= 30, "{}", a.len());
    for e in &a {
        assert!(e.t_s >= 0.0 && e.t_s <= 2.0 * year);
        assert!(e.magnitude.is_finite());
    }
}
