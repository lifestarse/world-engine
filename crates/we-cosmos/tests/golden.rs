//! Frozen fingerprints of default genesis models (subdivision 2). A change here is a change of the
//! planet chain and must bump a model version.
//!
//! `frozen_model_fingerprints` pins the model fingerprint: planet surface, sky system, orbit system
//! and the weather engine's CLIMATE INPUT hash (`WeatherEngine::climate_hash`). It does not see the
//! hourly weather the engine computes from that input, so `frozen_weather_output` pins a sample of
//! the engine's output (hourly samples at fixed points and hours) separately.
#![allow(clippy::unwrap_used)]

use we_contracts::genesis::GenesisSpec;
use we_contracts::world::LifeConfig;
use we_core::id::WorldSeed;
use we_cosmos::assembly::assemble_world;
use we_core::canon::Fingerprint;
use we_cosmos::{CosmosConfig, LifeService, PlanetCosmosService};
use we_sky::weather::engine::WeatherPoint;

/// (seed, planet id, model fingerprint hex)
const GOLDEN: &[(u64, u64, &str)] = &[
    (0, 6174993808030004085, "25c321c617bbf90d7dec4abbffd7aea6"),
    (1, 1808392036193359676, "5d9c347e9794394d834088aef5b680da"),
    (2, 9118909730662496012, "9322d769abdea181c97c4c399cb5e433"),
    (3, 4856463828135999586, "c5cfcca0c0f1f136ff7be9582755bd3a"),
];

fn current() -> Vec<(u64, u64, String)> {
    let life = LifeService::new(LifeConfig { human_share: 0.01 }, None).unwrap();
    (0..4u64)
        .map(|s| {
            let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: 2, planet_cache: 2, card_cache: 256, ..CosmosConfig::default() }).unwrap();
            let m = assemble_world(&cosmos, &life, WorldSeed(s), &GenesisSpec::default()).unwrap();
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
    (0, "587a04b2f193dbde96318e21b27c2f7a"),
    (1, "57319b2465486ea92e49f2eabc482bc3"),
    (2, "f007092d9cb445496a821cb6634c3ab2"),
    (3, "b9ca5337e0ef9b7488b30ab4f29efb0e"),
];

/// Fixed sample points (lat, lon in degrees; elevation from the planet) and start hours. Each start
/// hour is followed by 6 consecutive hours, so day/night and the hourly physics are both in the sample.
const POINTS: [(f64, f64); 3] = [(2.5, 10.0), (41.0, -73.0), (-33.0, 151.0)];
const START_H: [i64; 3] = [6, 24 * 97 + 11, 24 * 251 + 17];

static RAIN_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn weather_current() -> Vec<(u64, String)> {
    let life = LifeService::new(LifeConfig { human_share: 0.01 }, None).unwrap();
    (0..4u64)
        .map(|s| {
            let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: 2, planet_cache: 2, card_cache: 256, ..CosmosConfig::default() }).unwrap();
            let m = assemble_world(&cosmos, &life, WorldSeed(s), &GenesisSpec::default()).unwrap();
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
