//! we-planet: the planet half of s03 (2.1-2.7, 3.1-3.25, 4.1).
//!
//! A one-shot, seeded, physically motivated generator of one planet and a set of pure queries on
//! it: host star, body and orbit, interior, atmosphere and water state, an icosphere grid with
//! struct-of-arrays columns (`Dense<CellId, _>`), plates, relief, sea level, erosion, climate,
//! hydrology, biomes, resources, sub-cell sampling, channel geometry, validation and a content
//! fingerprint. Knows nothing about life beyond the atmosphere's life flags (the life half lives
//! in `we-cosmos`). Layer 1: takes plain numbers, no `we-contracts` (ARCHITECTURE.md 4.4).
//!
//! Three cost tiers share their first stages bit for bit: [`may_have_life`] (star + body) <
//! [`describe`] (+ interior, atmosphere) < [`generate`] (+ surface).
//!
//! Randomness: every named stream is a we-core `SeqRng` (ARCHITECTURE.md 5.3) keyed
//! `root(seed).domain("planet.stream").sub((planet_id, name))`; every sampled value is drawn in its
//! fixed order and only then replaced by an override (s03 3.1).
#![forbid(unsafe_code)]
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::needless_range_loop)]
#![allow(clippy::too_many_arguments)]

pub mod atmosphere;
pub mod carbon;
pub mod channel;
pub mod climate;
pub mod consts;
pub mod dawn;
pub mod error;
pub mod grid;
pub mod ground_water;
pub mod hydrology;
pub mod ice;
pub mod matter;
pub mod noise;
pub mod ocean;
pub mod ores;
pub mod overrides;
pub mod planet;
pub mod records;
pub mod refine;
pub mod relief;
pub mod river_water;
pub mod rng;
pub mod stellar;
pub mod surface;
pub mod tables;
pub mod validate;

pub use atmosphere::{boiling_k, es_bar, make_atmosphere};
pub use carbon::Carbon;
pub use channel::{bankfull_ratio, ChannelGeometry, ChannelLaw, KM3Y_TO_M3S};
pub use climate::{make_climate, pet_mm_y, Climate};
pub use consts::MODEL_VERSION;
pub use dawn::{Dawn, Place, Step, Waters, Way};
pub use error::PlanetError;
pub use grid::{grid, latlon_to_xyz, xyz_to_latlon, Grid};
pub use hydrology::{build_rivers, components, make_hydrology, Hydrology, Lake, River};
pub use matter::{Solids, StarMatter, GATHERED};
pub use noise::Noise;
pub use overrides::{MoonSpec, PlanetOverrides};
pub use river_water::{Basin, RiverNear, RiverWater};
pub use planet::{
    describe, generate, may_have_life, CellView, Col, Columns, FarCard, Planet, PlanetCard,
    PlanetData, Recipe, SurfaceSummary, Volcano, VolcanoKind, PLATE_POLE_DEG_MYR, VOLCANO_CALDERA,
    VOLCANO_LISTED,
};
pub use records::*;
pub use refine::{Gradient, RefinedPatch, RefinedSample, Sample};
pub use relief::{apply_sea_level, erode, make_relief, Relief, SeaLevel};
pub use rng::DOMAINS;
pub use stellar::{
    draw_perihelion, ground_radius, make_body, make_interior, make_star, plate_pull,
};
pub use surface::{classify_biome, make_resources, Landmass, Sea};
pub use tables::{BiomeTable, ResourceTable};
pub use validate::Violation;
pub use we_core::canon::Hash128 as Fingerprint;

/// The Earth preset (s03 2.3). A function because the moon list is a `Vec`.
pub fn earth() -> PlanetOverrides {
    PlanetOverrides::earth()
}

#[cfg(test)]
mod tests;

/// Event kinds this crate defines (none).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];
