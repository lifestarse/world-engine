//! Frozen fingerprints of default genesis models (subdivision 2). A change here is a change of the
//! planet chain and must bump a model version.
//!
//! `frozen_model_fingerprints` pins the model fingerprint: planet surface, sky system, orbit system
//! and the weather engine's CLIMATE INPUT hash (`WeatherEngine::climate_hash`). It does not see the
//! hourly weather the engine computes from that input, so `frozen_weather_output` pins a sample of
//! the engine's output (hourly samples at fixed points and hours) separately.
#![allow(clippy::unwrap_used)]

use we_contracts::genesis::GenesisSpec;
use we_core::id::WorldSeed;
use we_cosmos::assembly::assemble;
use we_core::canon::Fingerprint;
use we_cosmos::{CosmosConfig, PlanetCosmosService};
use we_sky::weather::engine::WeatherPoint;

/// (seed, planet id, model fingerprint hex)
const GOLDEN: &[(u64, u64, &str)] = &[
    (0, 6174993808030004085, "c3e3723a5d61cb3cec5af58b4047cbdc"),
    (1, 1808392036193359676, "21938e6012be36d918f68cdd880788a3"),
    (2, 9118909730662496012, "de55edd4d99c0a51edd4e71102a25484"),
    (3, 4856463828135999586, "d8393878c94aa7cd16284de1aeb0dc91"),
];

fn current() -> Vec<(u64, u64, String)> {
    (0..4u64)
        .map(|s| {
            let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: 2, planet_cache: 2, card_cache: 256, ..CosmosConfig::default() }).unwrap();
            let r = cosmos.try_genesis_world(WorldSeed(s), &GenesisSpec::default()).unwrap();
            let m = assemble(&cosmos, &r).unwrap();
            (s, m.refs.planet_id.0, m.fingerprints.model.hex())
        })
        .collect()
}

#[test]
fn frozen_model_fingerprints() {
    let got = current();
    let want: Vec<(u64, u64, String)> = GOLDEN.iter().map(|(s, p, h)| (*s, *p, (*h).to_string())).collect();
    assert_eq!(got, want, "regenerated: {got:?}");
}

/// (seed, fingerprint hex of the hourly weather sample). Baseline taken by integration v2 (we-cosmos
/// fixer, finding goldens:G8) from the weather engine as it stood then; not a review of the physics.
const WEATHER_GOLDEN: &[(u64, &str)] = &[
    (0, "4733a4ec382130fda8c1f93df038bdf0"),
    (1, "57319b2465486ea92e49f2eabc482bc3"),
    (2, "7b10285d5372a64d1612a43e81bad73a"),
    (3, "48d43c5bb2c8d794e7e4b9ad1dee5bd8"),
];

/// Fixed sample points (lat, lon in degrees; elevation from the planet) and start hours. Each start
/// hour is followed by 6 consecutive hours, so day/night and the hourly physics are both in the sample.
const POINTS: [(f64, f64); 3] = [(2.5, 10.0), (41.0, -73.0), (-33.0, 151.0)];
const START_H: [i64; 3] = [6, 24 * 97 + 11, 24 * 251 + 17];

static RAIN_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn weather_current() -> Vec<(u64, String)> {
    (0..4u64)
        .map(|s| {
            let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: 2, planet_cache: 2, card_cache: 256, ..CosmosConfig::default() }).unwrap();
            let r = cosmos.try_genesis_world(WorldSeed(s), &GenesisSpec::default()).unwrap();
            let m = assemble(&cosmos, &r).unwrap();
            let mut sample = Vec::new();
            for (lat, lon) in POINTS {
                for t0 in START_H {
                    sample.push(m.weather.hours(WeatherPoint::new(lat, lon), t0, 6).unwrap());
                }
            }
            let hours: Vec<_> = sample.iter().flatten().collect();
            if hours.iter().any(|h| h.precip_mm > 0.0) {
                RAIN_SEEN.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            assert!(hours.iter().any(|h| h.sun_elevation_deg > 0.0) && hours.iter().any(|h| h.sun_elevation_deg < 0.0), "seed {s}: day and night");
            (s, sample.fingerprint().hex())
        })
        .collect()
}

#[test]
fn frozen_weather_output() {
    let got = weather_current();
    // The sample must exercise precipitation somewhere, or a change of the rain physics could pass.
    assert!(RAIN_SEEN.load(std::sync::atomic::Ordering::Relaxed), "no precipitation hour in any sample");
    let want: Vec<(u64, String)> = WEATHER_GOLDEN.iter().map(|(s, h)| (*s, (*h).to_string())).collect();
    assert_eq!(got, want, "regenerated: {got:?}");
}
