//! Frozen fingerprints of default genesis models (subdivision 2). A change here is a change of the
//! planet chain (star -> orbits -> planet -> sky -> weather) and must bump a model version.
#![allow(clippy::unwrap_used)]

use we_contracts::genesis::GenesisSpec;
use we_contracts::world::LifeConfig;
use we_core::id::WorldSeed;
use we_cosmos::assembly::assemble_world;
use we_cosmos::{CosmosConfig, LifeService, PlanetCosmosService};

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
