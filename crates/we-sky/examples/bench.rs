//! Rough timing of the hot weather and sky queries (p4 6 performance target).
//! Wall-clock time is used only to print these numbers; it never reaches engine output.
//! Run: cargo run --release -p we-sky --example bench
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Instant;
use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::weather::engine::{WeatherEngine, WeatherPoint};
use we_sky::weather::fixtures;

fn time<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let v = f();
    println!("{label:<40} {:>10.3} ms", t.elapsed().as_secs_f64() * 1e3);
    v
}

fn main() {
    let (c, p) = fixtures::earth_like(1200);
    let e = time("build engine (1200 cells)", || WeatherEngine::new(c, p, Stream::root(WorldSeed(3))).unwrap());
    let pt = WeatherPoint::new(41.3, 12.7);
    time("24 hours, fresh site", || e.hours(pt, 4321, 24).unwrap());
    time("24 hours, warm site", || e.hours(pt, 4321, 24).unwrap());
    time("one year of hours, one site", || e.hours(pt, 0, 8766).unwrap());
    let pts: Vec<WeatherPoint> = fixtures::fibonacci_points(64).into_iter().map(|(la, lo)| WeatherPoint::new(la, lo)).collect();
    time("tile 64 points x 48 h", || e.hours_tile(&pts, 9000, 48).unwrap());
    time("planet_month stride 1", || e.planet_month(17.0, 1).unwrap());
    time("month detail", || e.month(pt, 30.0, true).unwrap());
    let sys = we_sky::system::build_system(&we_sky::system::earth_spec(), Stream::root(WorldSeed(1))).unwrap();
    time("10000 sun_at", || {
        let mut s = 0.0;
        for i in 0..10_000 {
            s += we_sky::sky::sun_at(&sys, 45.0, 10.0, f64::from(i) * 977.0).unwrap().altitude_deg;
        }
        s
    });
    let coasts: Vec<_> = fixtures::fibonacci_points(1000)
        .into_iter()
        .map(|(la, lo)| we_sky::tides::coast_response(&sys, &we_sky::tides::CoastPoint { lat: la, lon: lo, ..Default::default() }).unwrap())
        .collect();
    time("1000 coasts x 24 h, height_m each", || {
        let mut s = 0.0;
        for h in 0..24 {
            for c in &coasts {
                s += we_sky::tides::height_m(&sys, c, f64::from(h) * 3600.0);
            }
        }
        s
    });
    time("1000 coasts x 24 h, heights_batch", || {
        let mut s = 0.0;
        for h in 0..24 {
            s += we_sky::tides::heights_batch(&sys, &coasts, f64::from(h) * 3600.0).unwrap().iter().sum::<f64>();
        }
        s
    });
    time("tide_extrema 1 coast x 1 year", || we_sky::tides::tide_extrema(&sys, &coasts[0], 0.0, 365.25 * 86_400.0).unwrap().len());
}
