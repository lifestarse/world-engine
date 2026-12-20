//! Shared fixtures of the workspace tests hosted by we-world.
#![allow(dead_code)]
use we_contracts::genesis::GenesisSpec;
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_world::{Engine, EngineConfig};

/// A genesis spec with `persons` residents.
pub fn spec(persons: u32) -> GenesisSpec {
    let mut s: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
    s.persons = persons;
    s
}

/// A world without a planet: fast, deterministic, mild constant weather.
pub fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
    Engine::genesis(
        WorldSeed(seed),
        &spec(persons),
        EngineConfig::bare(),
        MemStore::new(),
    )
    .expect("bare genesis")
}

/// The full chain on a coarse planet (subdivision 2).
pub fn full_cfg() -> EngineConfig {
    EngineConfig {
        cosmos_subdiv: 2,
        ..EngineConfig::default()
    }
}
