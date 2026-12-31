//! Planet random streams (s03 3.1 on top of ARCHITECTURE.md 5.3).
//!
//! Every named stream of the Python model becomes a sequential view over one keyed stream:
//! `root(seed).domain("planet.stream").sub((planet_id, name))`. A normal deviate is the we-core
//! inverse-CDF normal (exactly one uniform per deviate), so the draw count never depends on data.
//!
//! Deviation from s03 3.1: the spec's `gauss` is a two-uniform Box-Muller deviate (Python
//! `random.gauss`). DECISIONS item 3 drops Python bit-compatibility and keeps one RNG scheme (we-core),
//! so every `gauss` here is we-core's one-uniform inverse CDF; the draw order of 3.3-3.6 is kept, with
//! one uniform per normal draw instead of two.

use we_core::id::WorldSeed;
use we_core::rng::{Domain, SeqRng, Stream};

/// Domain of all planet generation streams.
pub const STREAM_DOMAIN: Domain = Domain("planet.stream");
/// Domain of the per-river-edge meander streams of refinement.
pub const MEANDER_DOMAIN: Domain = Domain("planet.meander");

/// Every RNG domain this crate uses (ARCHITECTURE.md 5.3).
pub const DOMAINS: &[Domain] = &[STREAM_DOMAIN, MEANDER_DOMAIN];

/// Names of the sequential streams, in pipeline order. Part of the save format.
pub mod names {
    pub const STAR: &str = "star";
    pub const PLANET: &str = "planet";
    pub const PERIHELION: &str = "perihelion";
    pub const INTERIOR: &str = "interior";
    pub const ATMOSPHERE: &str = "atmosphere";
    /// The luck of life on its way ([`crate::dawn`]).
    pub const DAWN: &str = "dawn";
    pub const RELIEF: &str = "relief";
    pub const RELIEF_NOISE: &str = "relief-noise";
    pub const RESOURCES: &str = "resources";
    pub const REFINE_WARP: &str = "refine-warp";
    pub const REFINE_DETAIL: &str = "refine-detail";
    /// The weather of the years whose floods are remembered ([`crate::river_water`]).
    pub const REMEMBERED: &str = "remembered";
}

/// The named generation stream of a planet.
pub fn stream(seed: u64, planet_id: u64, name: &str) -> SeqRng {
    Stream::root(WorldSeed(seed))
        .domain(STREAM_DOMAIN)
        .sub((planet_id, name))
        .seq()
}

/// The meander stream of the river edge leaving cell `a` (Python "meander:{a}").
pub fn meander_stream(seed: u64, planet_id: u64, a: u32) -> SeqRng {
    Stream::root(WorldSeed(seed))
        .domain(MEANDER_DOMAIN)
        .sub((planet_id, a))
        .seq()
}

/// `gauss(mu, sigma)` of the spec: one uniform, inverse CDF.
#[inline]
pub fn gauss(rng: &mut SeqRng, mu: f64, sigma: f64) -> f64 {
    rng.normal_with(mu, sigma)
}

/// `U()` of the spec: uniform in [0, 1).
#[inline]
pub fn u(rng: &mut SeqRng) -> f64 {
    rng.unit()
}

/// `floor(U()*n)` of the spec as an unbiased index in [0, n).
#[inline]
pub fn index(rng: &mut SeqRng, n: usize) -> usize {
    rng.below(n as u64) as usize
}
