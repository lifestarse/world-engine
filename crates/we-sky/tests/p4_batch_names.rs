//! p4 8 [NEW] items: batch/tile evaluation equals per-point evaluation, seeded storm names,
//! and a performance check (ignored by default; run in release with --ignored).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::OnceLock;
use we_core::id::WorldSeed;
use we_core::rng::Stream;
use we_sky::weather::engine::*;
use we_sky::weather::fixtures;
use we_sky::weather::storms::{storm_name_index, STORM_NAME_TABLE};

fn seed(n: u64) -> Stream {
    Stream::root(WorldSeed(n))
}

fn earth() -> &'static WeatherEngine {
    static E: OnceLock<WeatherEngine> = OnceLock::new();
    E.get_or_init(|| {
        let (c, p) = fixtures::earth_like(1200);
        WeatherEngine::new(c, p, seed(7)).unwrap()
    })
}

fn points() -> Vec<WeatherPoint> {
    vec![
        WeatherPoint::new(45.0, -90.0),
        WeatherPoint::new(-33.0, 150.0),
        WeatherPoint::new(15.0, -40.0),
        WeatherPoint::at(48.0, 15.0, 1200.0),
        WeatherPoint::new(90.0, 33.0),
        WeatherPoint::new(20.0, 130.0),
    ]
}

#[test]
fn tile_equals_per_point_hours() {
    let (c, p) = fixtures::earth_like(1200);
    let tile_engine = WeatherEngine::new(c, p, seed(7)).unwrap();
    let pts = points();
    // Odd window crossing several day boundaries and starting mid-day, also negative time.
    for &(t0, n) in &[(-37_i64, 61_usize), (1000, 1), (5003, 100), (12, 0)] {
        let tile = tile_engine.hours_tile(&pts, t0, n).unwrap();
        assert_eq!(tile.len(), pts.len());
        for (p, rows) in pts.iter().zip(&tile) {
            let one = earth().hours(*p, t0, n).unwrap();
            assert_eq!(rows.len(), n);
            assert_eq!(rows, &one, "tile differs at {p:?} t0 {t0}");
            for (k, r) in rows.iter().enumerate() {
                assert_eq!(r.t_h, t0 + k as i64);
            }
        }
    }
    // After clearing every cache the tile is unchanged (shared active-storm cache is pure).
    let a = tile_engine.hours_tile(&pts, 7000, 48).unwrap();
    tile_engine.clear_caches();
    let b = tile_engine.hours_tile(&pts, 7000, 48).unwrap();
    assert_eq!(a, b);
}

#[test]
fn tile_rejects_bad_points() {
    let bad = [WeatherPoint::new(45.0, 0.0), WeatherPoint::new(200.0, 0.0)];
    assert!(earth().hours_tile(&bad, 0, 5).is_err());
    let inf = [WeatherPoint::new(10.0, f64::INFINITY)];
    assert!(earth().hours_tile(&inf, 0, 5).is_err());
}

#[test]
fn storm_names_are_seeded_and_stable() {
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0;
    for day in 0..60 {
        for s in earth().storms_born_on(day).iter() {
            assert!(s.name_index < STORM_NAME_TABLE);
            assert_eq!(s.name_index, storm_name_index(seed(7), s.id));
            seen.insert(s.name_index);
            total += 1;
        }
    }
    assert!(total > 50, "too few storms: {total}");
    // Names spread over the table: at most a few collisions.
    assert!(seen.len() * 10 >= total * 9, "{} distinct of {total}", seen.len());
    // A different seed renames storms; the same seed in a fresh engine keeps them.
    let (c, p) = fixtures::earth_like(1200);
    let same = WeatherEngine::new(c.clone(), p.clone(), seed(7)).unwrap();
    let other = WeatherEngine::new(c, p, seed(8)).unwrap();
    let a: Vec<u32> = earth().storms_born_on(10).iter().map(|s| s.name_index).collect();
    let b: Vec<u32> = same.storms_born_on(10).iter().map(|s| s.name_index).collect();
    assert_eq!(a, b);
    let id = earth().storms_born_on(10)[0].id;
    assert_ne!(storm_name_index(seed(7), id), storm_name_index(seed(8), id));
    let _ = other;
}

#[test]
fn listing_carries_the_name() {
    let mut checked = 0;
    for t in (0..2400).step_by(37) {
        for row in earth().storms_at(t as f64).unwrap() {
            let born = earth().storms_born_on(row.id.birth_day);
            let s = born.iter().find(|s| s.id == row.id).unwrap();
            assert_eq!(row.name_index, s.name_index);
            checked += 1;
        }
    }
    assert!(checked > 0);
}

/// p4 6: Python takes < 3 s for 24 hours at a fresh site and < 5 s for planet_month; the Rust target
/// is 100x faster: 30 ms and 50 ms. Wall-clock timing is only for this check, never for engine output.
/// Run with: cargo test --release -p we-sky --test p4_batch_names -- --ignored
#[test]
#[ignore = "wall-clock perf target; run with: cargo test --release -p we-sky --test p4_batch_names -- --ignored"]
fn performance_targets() {
    let (c, p) = fixtures::earth_like(1200);
    let e = WeatherEngine::new(c, p, seed(3)).unwrap();
    let t = std::time::Instant::now();
    let rows = e.hours(WeatherPoint::new(41.3, 12.7), 4321, 24).unwrap();
    let fresh = t.elapsed();
    assert_eq!(rows.len(), 24);
    let t = std::time::Instant::now();
    let pm = e.planet_month(17.0, 1).unwrap();
    let month = t.elapsed();
    let _ = pm;
    eprintln!("24 fresh hours: {fresh:?}; planet_month: {month:?}");
    assert!(fresh.as_secs_f64() < 0.03, "24 fresh hours took {fresh:?}");
    assert!(month.as_secs_f64() < 0.05, "planet_month took {month:?}");
}
