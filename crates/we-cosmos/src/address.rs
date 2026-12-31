//! The implicit address tree of the cosmos (s02 2.6, 3.5).
//!
//! Nothing is stored: every node (supercluster, cluster, galaxy, star, planet and the four
//! sub-planet levels) is a pure function of `(seed, path)`. A path is the list of child indices
//! from the universe root. Positions are fixed point (`i128`, 1 unit = 1e-6 light year,
//! ARCHITECTURE.md 5.4), so nearby places never suffer the catastrophic cancellation of the
//! Python f64 coordinates (s02 7.1): absolute coordinates reach 4e16 ly = 4e22 units, far inside
//! `i128`.
//!
//! Hashing is the one keyed scheme of we-core (ARCHITECTURE.md 12.1): the Python `h64` vectors
//! are not reproduced; the vectors in the tests below are this engine's goldens.

use crate::error::{CosmosError, CosmosResult};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use we_astro::orbits::gen::DEFAULT_HOST_AGE_YR;
use we_astro::orbits::PlanetKind;
use we_astro::stars::{growth, MatterHistory};
use we_contracts::world::PlanetRef;
use we_core::canon::Wide;
use we_core::id::{derive_id, PlanetId, WorldSeed};
use we_core::rng::{Domain, Stream};

/// Fan-out draws of the hashed levels.
pub const FANOUT_DOMAIN: Domain = Domain("cosmos.fanout");
/// Affine star permutation of a galaxy.
pub const STAR_MAP_DOMAIN: Domain = Domain("cosmos.star_map");
/// The matter of a galaxy.
pub const GALAXY_DOMAIN: Domain = Domain("cosmos.galaxy");
/// Position of a star inside its lattice cell.
pub const STAR_CELL_DOMAIN: Domain = Domain("cosmos.star_cell");
/// Offsets of non-star nodes inside their parents.
pub const POS_DOMAIN: Domain = Domain("cosmos.pos");
/// Planet ids.
pub const PLANET_ID_DOMAIN: Domain = Domain("cosmos.planet_id");
/// The first (genesis) world of a seed.
pub const FIRST_WORLD_DOMAIN: Domain = Domain("cosmos.first_world");

/// Levels of the tree; the numeric value is the depth of a node of that level (s02 2.6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Universe = 0,
    Supercluster = 1,
    Cluster = 2,
    Galaxy = 3,
    StarSystem = 4,
    Planet = 5,
    State = 6,
    City = 7,
    District = 8,
    Place = 9,
}

impl Level {
    pub const ALL: [Level; 10] = [
        Level::Universe,
        Level::Supercluster,
        Level::Cluster,
        Level::Galaxy,
        Level::StarSystem,
        Level::Planet,
        Level::State,
        Level::City,
        Level::District,
        Level::Place,
    ];
    /// The level a path of this length names.
    pub fn of_depth(depth: usize) -> Option<Level> {
        Level::ALL.get(depth).copied()
    }
    pub fn depth(self) -> usize {
        self as usize
    }
}

/// A path of child indices; `len` = depth = level of the node it names (at most 9).
pub type Path = SmallVec<[u64; 9]>;

/// Deepest path (a place).
pub const MAX_DEPTH: usize = 9;
/// Depth of a planet path: the "implicit 5-level tree" of the crate brief.
pub const PLANET_DEPTH: usize = 5;
/// Depth of a star-system path.
pub const SYSTEM_DEPTH: usize = 4;

/// Superclusters per universe (s02 2.6 FANOUT d0).
pub const SUPERCLUSTERS: u64 = 10_000_000;
/// Clusters per supercluster (d1).
pub const CLUSTERS: u64 = 100;
/// Galaxies per cluster (d2).
pub const GALAXIES: u64 = 1000;
/// Most stars a galaxy of the tree has (d3); how many it has follows from its matter ([`galaxy`]).
pub const STARS: u64 = STAR_CELLS;
/// States per planet (d5).
pub const STATES: u64 = 64;
/// Places per district (d8).
pub const PLACES: u64 = 8;
/// Numbers a planet of a star may have; how many it has follows from its disk ([`crate::chain::system_of`]).
pub const PLANETS: u64 = 64;
/// Hashed fan-out bounds (inclusive): cities per state, districts per city.
pub const CITIES_RANGE: (u64, u64) = (3, 12);
pub const DISTRICTS_RANGE: (u64, u64) = (4, 20);

/// Lattice of a galaxy per axis: 10^12 cells, each with at most one star.
pub const STAR_GRID: u64 = 10_000;
/// Cells of the lattice.
pub const STAR_CELLS: u64 = STAR_GRID * STAR_GRID * STAR_GRID;
/// The disk of a galaxy ends at so many of its lengths, and its stars lie so thick against that length: 300 pc of 2600.
pub const DISK_ENDS: f64 = 12.0;
pub const DISK_THICK: f64 = 0.115;
/// Light years in a parsec.
pub const LY_PER_PC: f64 = 3.261_563_777;
/// Superclusters lie in a cube with so many to a side; 216^3 holds them all.
pub const SECTOR_GRID: u64 = 216;
/// \[A\] Galaxies of one cluster lie so much closer than the mean: a lump of the cosmic web that has stopped spreading.
pub const CLUSTER_CLOSER: f64 = 5.5;

/// Fixed-point units per light year (ARCHITECTURE.md 5.4: 1 unit = 1e-6 ly, about 0.063 AU).
pub const UNITS_PER_LY: i128 = 1_000_000;
/// Half-extent of the offset of a planet inside its system, units (1e-3 ly). Sub-planet levels have no cosmic offset:
/// places on a planet are located by the planet surface model, so their cosmic position is the planet's.
const PLANET_UNITS: i128 = 1000;

/// Edge of the cube of one supercluster and half-extents of clusters and galaxies in it, units. They follow from the count
/// of matter: so many galaxies need the space that holds the matter of their lumps.
fn spans() -> &'static [i128; 3] {
    static ONE: OnceLock<[i128; 3]> = OnceLock::new();
    ONE.get_or_init(|| {
        let mpc3 = (CLUSTERS * GALAXIES) as f64 / growth::galaxies().1;
        let units = |mpc3: f64| {
            (we_core::math::cbrt(mpc3) * 1.0e6 * LY_PER_PC * UNITS_PER_LY as f64) as i128
        };
        let one = units(mpc3 / CLUSTERS as f64 / CLUSTER_CLOSER);
        [units(mpc3), units(mpc3) / 2 - one / 2, one / 2]
    })
}

/// [NEW] What a galaxy of the tree is made of: its lump is drawn among all lumps of the universe, all else follows.
#[derive(Copy, Clone, Debug)]
pub struct GalaxyFacts {
    pub halo_msun: f64,
    pub history: &'static MatterHistory,
    pub stars: u64,
    /// Length of its disk, ly.
    pub disk_ly: f64,
}

pub fn galaxy(seed: WorldSeed, path: [u64; 3]) -> CosmosResult<GalaxyFacts> {
    let u = Stream::root(seed).domain(GALAXY_DOMAIN).unit(path);
    let halo_msun = growth::drawn_lump(u);
    let history = MatterHistory::of_halo(halo_msun)?;
    Ok(GalaxyFacts {
        halo_msun,
        history,
        stars: (history.stars_now as u64).clamp(1, STARS),
        disk_ly: growth::disk_length_pc(halo_msun) * LY_PER_PC,
    })
}
const FRAC_BITS: u32 = 21;

/// The path as text: components joined by "/" ("" for the root).
pub fn key(path: &[u64]) -> String {
    path.iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join("/")
}

/// Children of the node named by `path` (0 below places).
pub fn fanout(seed: WorldSeed, path: &[u64]) -> u64 {
    let hashed = |(lo, hi): (u64, u64)| {
        lo + Stream::root(seed).domain(FANOUT_DOMAIN).u64(path) % (hi - lo + 1)
    };
    match path.len() {
        0 => SUPERCLUSTERS,
        1 => CLUSTERS,
        2 => GALAXIES,
        3 => galaxy(seed, [path[0], path[1], path[2]]).map_or(0, |g| g.stars),
        4 => PLANETS,
        5 => STATES,
        6 => hashed(CITIES_RANGE),
        7 => hashed(DISTRICTS_RANGE),
        8 => PLACES,
        _ => 0,
    }
}

/// Check a path: at most nine levels, every component inside its parent's fan-out.
pub fn validate(seed: WorldSeed, path: &[u64]) -> CosmosResult<Path> {
    if path.len() > MAX_DEPTH {
        return Err(CosmosError::PathTooLong(path.len()));
    }
    for (index, &value) in path.iter().enumerate() {
        let f = fanout(seed, &path[..index]);
        if value >= f {
            return Err(CosmosError::BadComponent {
                index,
                value,
                fanout: f,
            });
        }
    }
    Ok(Path::from_slice(path))
}

/// Convert the signed components of a contract path; negatives are refused.
pub fn path_from_i64<const N: usize>(path: [i64; N]) -> CosmosResult<[u64; N]> {
    let mut out = [0u64; N];
    for (index, &v) in path.iter().enumerate() {
        out[index] =
            u64::try_from(v).map_err(|_| CosmosError::NegativeComponent { index, value: v })?;
    }
    Ok(out)
}

/// The inverse conversion (components are far below 2^63).
pub fn path_to_i64<const N: usize>(path: [u64; N]) -> [i64; N] {
    let mut out = [0i64; N];
    for (i, &v) in path.iter().enumerate() {
        out[i] = i64::try_from(v).unwrap_or(i64::MAX);
    }
    out
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// a^-1 mod n by the extended Euclid algorithm (a and n coprime).
fn mod_inverse(a: u64, n: u64) -> u64 {
    let (mut old_r, mut r) = (i128::from(a), i128::from(n));
    let (mut old_s, mut s) = (1i128, 0i128);
    while r != 0 {
        let q = old_r / r;
        (old_r, r) = (r, old_r - q * r);
        (old_s, s) = (s, old_s - q * s);
    }
    old_s.rem_euclid(i128::from(n)) as u64
}

/// The bijective star lattice of one galaxy (s02 3.5): star index -> cell by an affine
/// permutation, so stars are findable by coordinates and no two share a cell.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct StarMap {
    pub a: u64,
    pub b: u64,
    pub inv: u64,
    pub stars: u64,
    /// Length of the disk, ly.
    pub disk_ly: f64,
    cells: Stream,
}

impl StarMap {
    pub fn new(seed: WorldSeed, galaxy: [u64; 3]) -> CosmosResult<StarMap> {
        let facts = self::galaxy(seed, galaxy)?;
        let s = Stream::root(seed).domain(STAR_MAP_DOMAIN).sub(galaxy);
        let n = STAR_CELLS;
        let mut a = 1 + s.u64("a") % (n - 1);
        while gcd(a, n) != 1 {
            a = a % (n - 1) + 1;
        }
        let b = s.u64("b") % n;
        Ok(StarMap {
            a,
            b,
            inv: mod_inverse(a, n),
            stars: facts.stars,
            disk_ly: facts.disk_ly,
            cells: Stream::root(seed).domain(STAR_CELL_DOMAIN).sub(galaxy),
        })
    }
    /// Lattice cell of a star.
    pub fn cell(&self, star: u64) -> u64 {
        ((u128::from(self.a) * u128::from(star) + u128::from(self.b)) % u128::from(STAR_CELLS))
            as u64
    }
    /// Star of a cell; None for the cells that stay empty.
    pub fn star(&self, cell: u64) -> Option<u64> {
        let n = u128::from(STAR_CELLS);
        let c = (u128::from(cell % STAR_CELLS) + n - u128::from(self.b)) % n;
        let s = (u128::from(self.inv) * c % n) as u64;
        (s < self.stars).then_some(s)
    }
    /// 63 random bits of a cell: three 21-bit in-cell fractions.
    pub fn cell_bits(&self, cell: u64) -> u64 {
        self.cells.u64(cell)
    }
    /// Lattice index (x, y, z) of a cell.
    pub fn index(cell: u64) -> [u64; 3] {
        [
            cell % STAR_GRID,
            (cell / STAR_GRID) % STAR_GRID,
            cell / (STAR_GRID * STAR_GRID),
        ]
    }
    /// Cell of a lattice index.
    pub fn cell_of_index(idx: [u64; 3]) -> u64 {
        idx[0] + STAR_GRID * (idx[1] + STAR_GRID * idx[2])
    }
    /// The lattice is even in the count of stars, not in space: its first axis runs outwards through the disk, the second
    /// around it, the third up through it. This is the place of a point of it, ly from the centre.
    fn place(&self, at: [f64; 3]) -> [f64; 3] {
        let r = self.disk_ly * radius_of(at[0]);
        let angle = we_core::math::TAU * at[1];
        let up = 2.0 * at[2] - 1.0;
        let z = -DISK_THICK * self.disk_ly * we_core::math::ln(1.0 - up.abs().min(1.0 - 1e-9));
        [
            r * we_core::math::cos(angle),
            r * we_core::math::sin(angle),
            if up < 0.0 { -z } else { z },
        ]
    }
    /// Offset of the star of `cell` from the galaxy centre, units.
    pub fn cell_offset_units(&self, cell: u64) -> [i128; 3] {
        let (idx, bits) = (StarMap::index(cell), self.cell_bits(cell));
        let at = [0u32, 1, 2].map(|k| {
            let frac = ((bits >> (FRAC_BITS * k)) & 0x1F_FFFF) as f64 / (1u64 << FRAC_BITS) as f64;
            (idx[k as usize] as f64 + frac) / STAR_GRID as f64
        });
        self.place(at).map(|x| (x * UNITS_PER_LY as f64) as i128)
    }
    /// Offset of a star from the galaxy centre, units.
    pub fn star_offset_units(&self, star: u64) -> [i128; 3] {
        self.cell_offset_units(self.cell(star))
    }
}

/// Share of the stars of a disk within `x` of its lengths, of those within [`DISK_ENDS`].
fn within(x: f64) -> f64 {
    let f = |x: f64| 1.0 - (1.0 + x) * we_core::math::exp(-x);
    f(x) / f(DISK_ENDS)
}

/// The inverse of [`within`].
fn radius_of(share: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, DISK_ENDS);
    for _ in 0..52 {
        let mid = 0.5 * (lo + hi);
        if within(mid) < share {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// Offset of node `part` inside its parent along one axis, in units.
pub fn offset_units(seed: WorldSeed, part: &[u64], axis: usize) -> i128 {
    let d = part.len();
    if d == 0 || d > PLANET_DEPTH || axis > 2 {
        return 0;
    }
    if d == SYSTEM_DEPTH {
        return StarMap::new(seed, [part[0], part[1], part[2]])
            .map_or(0, |map| map.star_offset_units(part[3])[axis]);
    }
    let scale = match d {
        1 => 0,
        2 => spans()[1],
        3 => spans()[2],
        _ => PLANET_UNITS,
    };
    let h = Stream::root(seed)
        .domain(POS_DOMAIN)
        .sub(part)
        .u64(axis as u64);
    let mut v = ((u128::from(h) * (2 * scale) as u128) >> 64) as i128 - scale;
    if d == 1 {
        let i = [
            part[0] % SECTOR_GRID,
            (part[0] / SECTOR_GRID) % SECTOR_GRID,
            part[0] / (SECTOR_GRID * SECTOR_GRID),
        ][axis];
        v += (i128::from(i) - i128::from(SECTOR_GRID / 2)) * spans()[0];
    }
    v
}

/// A cosmic position in fixed point (1 unit = 1e-6 ly), relative to the universe root.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct CosmicPos {
    pub units: [i128; 3],
}

impl Serialize for CosmicPos {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        [
            Wide(self.units[0]),
            Wide(self.units[1]),
            Wide(self.units[2]),
        ]
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for CosmicPos {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<CosmicPos, D::Error> {
        let [x, y, z] = <[Wide; 3]>::deserialize(d)?;
        Ok(CosmicPos {
            units: [x.0, y.0, z.0],
        })
    }
}

impl CosmicPos {
    /// Lossy light years (only for display: absolute values lose the sub-ly digits).
    pub fn to_ly(self) -> [f64; 3] {
        [
            units_to_ly(self.units[0]),
            units_to_ly(self.units[1]),
            units_to_ly(self.units[2]),
        ]
    }
    /// Exact difference self - other, units.
    pub fn minus(self, o: CosmicPos) -> [i128; 3] {
        [
            self.units[0] - o.units[0],
            self.units[1] - o.units[1],
            self.units[2] - o.units[2],
        ]
    }
    /// Distance in light years; the subtraction is exact, only the norm is floating point.
    pub fn distance_ly(self, o: CosmicPos) -> f64 {
        norm_ly(self.minus(o))
    }
}

/// Units to light years.
pub fn units_to_ly(u: i128) -> f64 {
    u as f64 / UNITS_PER_LY as f64
}

fn norm_ly(d: [i128; 3]) -> f64 {
    let (x, y, z) = (units_to_ly(d[0]), units_to_ly(d[1]), units_to_ly(d[2]));
    we_core::math::sqrt(x * x + y * y + z * z)
}

/// Position of a node: the sum of the offsets of all its prefixes.
pub fn position(seed: WorldSeed, path: &[u64]) -> CosmicPos {
    let mut units = [0i128; 3];
    for d in 1..=path.len().min(PLANET_DEPTH) {
        for (axis, u) in units.iter_mut().enumerate() {
            *u += offset_units(seed, &path[..d], axis);
        }
    }
    CosmicPos { units }
}

/// Length of the common prefix of two paths.
pub fn common(a: &[u64], b: &[u64]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// Distance between two nodes, ly: only the offsets below the common ancestor are summed.
pub fn distance_ly(seed: WorldSeed, a: &[u64], b: &[u64]) -> f64 {
    let c = common(a, b);
    let below = |p: &[u64]| {
        let mut u = [0i128; 3];
        for d in (c + 1)..=p.len().min(PLANET_DEPTH) {
            for (axis, x) in u.iter_mut().enumerate() {
                *x += offset_units(seed, &p[..d], axis);
            }
        }
        u
    };
    let (pa, pb) = (below(a), below(b));
    norm_ly([pa[0] - pb[0], pa[1] - pb[1], pa[2] - pb[2]])
}

/// Planet id: 63-bit keyed hash of the full five-level path (fixes the non-unique id of s02 7.14).
pub fn planet_id(seed: WorldSeed, path: &[u64; 5]) -> PlanetId {
    derive_id(Stream::root(seed).domain(PLANET_ID_DOMAIN), path)
}

/// The path of a planet ref, after the address check (every component inside its parent's fan-out)
/// and the forgery check (the id must be the hash of the path). The fields of a ref are public and
/// a path outside the tree hashes like any other, so a matching id alone proves nothing.
pub fn check_ref(r: &PlanetRef) -> CosmosResult<[u64; 5]> {
    let p = path_from_i64(r.path)?;
    validate(r.seed, &p)?;
    if planet_id(r.seed, &p) != r.planet_id {
        return Err(CosmosError::ForgedRef);
    }
    Ok(p)
}

/// The designated first world of a seed (s02 3.9 first_path): a keyed pick of a star among all stars, so a galaxy of many
/// stars is hit more often than a small one, and of one of the star's planets with ground. Only galaxies that had the
/// stuff for worlds are asked.
pub fn first_path(seed: WorldSeed) -> [u64; 5] {
    static KEPT: Mutex<BTreeMap<u64, [u64; 5]>> = Mutex::new(BTreeMap::new());
    let lock = || KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(hit) = lock().get(&seed.0) {
        return *hit;
    }
    let path = drawn_first_path(seed);
    lock().insert(seed.0, path);
    path
}

/// \[A\] Least iron of the gas, dex against the Sun, where a first world is looked for. In poorer gas hardly one star in
/// thousands has a planet with rock and water enough: such galaxies are there, but nobody begins in them.
const FIRST_FEH: f64 = -0.5;

/// Whether the stars of a galaxy that are as old as the Sun had something to make worlds of.
pub(crate) fn has_stuff(seed: WorldSeed, at: [u64; 3]) -> bool {
    let born = we_astro::stars::cosmology::t_now() - DEFAULT_HOST_AGE_YR;
    galaxy(seed, at).is_ok_and(|g| g.history.feh_at(born).is_ok_and(|x| x >= FIRST_FEH))
}

fn drawn_first_path(seed: WorldSeed) -> [u64; 5] {
    let k = Stream::root(seed).domain(FIRST_WORLD_DOMAIN);
    let mut last = [0; 5];
    for n in 0..4096u64 {
        let at = [
            k.u64(("s", n)) % SUPERCLUSTERS,
            k.u64(("c", n)) % CLUSTERS,
            k.u64(("g", n)) % GALAXIES,
        ];
        let star = k.u64(("z", n)) % STARS;
        let system = [at[0], at[1], at[2], star];
        if star >= fanout(seed, &at) || !has_stuff(seed, at) {
            continue;
        }
        let Ok(found) = crate::chain::system_of(seed, &system) else {
            continue;
        };
        let solid: Vec<u64> = (found.1.iter())
            .flat_map(|s| s.planets.iter().zip(0u64..))
            .filter(|(p, _)| p.kind == PlanetKind::Rocky)
            .map(|(_, i)| i)
            .collect();
        if !solid.is_empty() {
            let p = solid[(k.u64(("p", n)) % solid.len() as u64) as usize];
            last = [at[0], at[1], at[2], star, p];
            break;
        }
    }
    last
}

/// A neighbouring star of the same galaxy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NearStar {
    pub system: [u64; 4],
    pub gap_ly: f64,
}

/// Largest radius of [`stars_within`], ly (the scan visits (2 ceil(r / 21.5) + 1)^3 cells).
pub const MAX_NEIGHBOUR_RADIUS_LY: f64 = 100.0;

/// [NEW] Stars of the same galaxy within `radius_ly` of a star, nearest first (ties by star
/// index); the star itself is not listed. The bijective lattice makes this a bounded cell scan;
/// it replaces the neighbourhood part of the dropped star-tube query (DECISIONS.md 2).
pub fn stars_within(
    seed: WorldSeed,
    system: [u64; 4],
    radius_ly: f64,
) -> CosmosResult<Vec<NearStar>> {
    if !(radius_ly > 0.0) || radius_ly > MAX_NEIGHBOUR_RADIUS_LY {
        return Err(CosmosError::BadArg("radius_ly must be in (0, 100]"));
    }
    validate(seed, &system)?;
    let galaxy = [system[0], system[1], system[2]];
    let map = StarMap::new(seed, galaxy)?;
    let home_cell = map.cell(system[3]);
    let home = map.star_offset_units(system[3]);
    let (x, y, z) = (
        units_to_ly(home[0]),
        units_to_ly(home[1]),
        units_to_ly(home[2]),
    );
    let r = we_core::math::hypot(x, y);
    // The part of the lattice that covers the ball: a ring, a sector of it and a layer.
    let g = STAR_GRID as i64;
    let line = |share: f64| (share * STAR_GRID as f64).floor() as i64;
    let ring = |r: f64| line(within((r / map.disk_ly).clamp(0.0, DISK_ENDS)));
    let layer = |z: f64| {
        let part = 0.5 * (1.0 - we_core::math::exp(-z.abs() / (DISK_THICK * map.disk_ly)));
        line(if z < 0.0 { 0.5 - part } else { 0.5 + part }).clamp(0, g - 1)
    };
    let half = if r > radius_ly {
        we_core::math::asin(radius_ly / r) / we_core::math::TAU
    } else {
        0.5
    };
    let angle = we_core::math::atan2(y, x) / we_core::math::TAU;
    let (from, till) = (
        line(angle - half),
        line(angle + half).min(line(angle - half) + g - 1),
    );
    let mut out = Vec::new();
    for up in layer(z - radius_ly)..=layer(z + radius_ly) {
        for around in from..=till {
            for ring in ring(r - radius_ly)..=ring(r + radius_ly).min(g - 1) {
                let at = [ring as u64, around.rem_euclid(g) as u64, up as u64];
                let cell = StarMap::cell_of_index(at);
                if cell == home_cell {
                    continue;
                }
                let Some(star) = map.star(cell) else { continue };
                let p = map.cell_offset_units(cell);
                let gap = norm_ly([p[0] - home[0], p[1] - home[1], p[2] - home[2]]);
                if gap <= radius_ly {
                    out.push(NearStar {
                        system: [galaxy[0], galaxy[1], galaxy[2], star],
                        gap_ly: gap,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.gap_ly
            .total_cmp(&b.gap_ly)
            .then(a.system[3].cmp(&b.system[3]))
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: WorldSeed = WorldSeed(7);

    #[test]
    fn fanout_bounds_and_determinism() {
        assert_eq!(fanout(S, &[]), 10_000_000);
        assert_eq!(fanout(S, &[1]), 100);
        assert_eq!(fanout(S, &[1, 2]), 1000);
        // A galaxy has the stars that its matter made, and any star the same numbers for its planets.
        let stars = fanout(S, &[1, 2, 3]);
        assert_eq!(stars, galaxy(S, [1, 2, 3]).unwrap().stars);
        assert!((1_000_000..STARS).contains(&stars), "{stars}");
        assert_ne!(stars, fanout(S, &[1, 2, 4]));
        assert_ne!(stars, fanout(WorldSeed(8), &[1, 2, 3]));
        assert_eq!(fanout(S, &[1, 2, 3, 4]), PLANETS);
        assert_eq!(fanout(S, &[0; 5]), 64);
        assert_eq!(fanout(S, &[0; 8]), 8);
        assert_eq!(fanout(S, &[0; 9]), 0);
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..400u64 {
            seen.insert(fanout(S, &[0, 0, 0, 0, 0, i]));
            assert!((3..=12).contains(&fanout(S, &[0, 0, 0, 0, 0, i % 64])));
            assert!((4..=20).contains(&fanout(S, &[0, 0, 0, 0, 0, 0, i % 3])));
        }
        assert_eq!(seen.len(), 10, "every number of cities occurs");
        assert_ne!(
            (0..50u64)
                .map(|i| fanout(S, &[0, 0, 0, 0, 0, i]))
                .collect::<Vec<_>>(),
            (0..50u64)
                .map(|i| fanout(WorldSeed(8), &[0, 0, 0, 0, 0, i]))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn validation() {
        assert!(validate(S, &[]).is_ok());
        let last = fanout(S, &[9_999_999, 99, 999]) - 1;
        assert!(validate(S, &[9_999_999, 99, 999, last]).is_ok());
        assert!(validate(S, &[9_999_999, 99, 999, last + 1]).is_err());
        assert!(matches!(
            validate(S, &[10_000_000]),
            Err(CosmosError::BadComponent { index: 0, .. })
        ));
        assert!(matches!(
            validate(S, &[0, 0, 0, STARS]),
            Err(CosmosError::BadComponent { index: 3, .. })
        ));
        let n = fanout(S, &[0, 0, 0, 5]);
        assert!(validate(S, &[0, 0, 0, 5, n - 1]).is_ok());
        assert!(validate(S, &[0, 0, 0, 5, n]).is_err());
        assert!(matches!(
            validate(S, &[0; 10]),
            Err(CosmosError::PathTooLong(10))
        ));
        assert_eq!(
            path_from_i64([0, -1, 0]),
            Err(CosmosError::NegativeComponent {
                index: 1,
                value: -1
            })
        );
        assert_eq!(path_to_i64(path_from_i64([3, 4, 5]).unwrap()), [3, 4, 5]);
        assert_eq!(key(&[4, 70, 868]), "4/70/868");
        assert_eq!(key(&[]), "");
    }

    #[test]
    fn star_map_is_a_bijection() {
        for galaxy in [[0, 0, 0], [5, 6, 7]] {
            let m = StarMap::new(S, galaxy).unwrap();
            assert_eq!(gcd(m.a, STAR_CELLS), 1);
            assert_eq!(
                (u128::from(m.a) * u128::from(m.inv)) % u128::from(STAR_CELLS),
                1
            );
            for star in [0, 1, 2, 12345, m.stars - 1, m.stars / 3] {
                let c = m.cell(star);
                assert!(c < STAR_CELLS);
                assert_eq!(m.star(c), Some(star));
                // The disk ends at so many of its lengths, and its thickest tail at ln(1e9) of its thicknesses.
                let o = m.star_offset_units(star).map(units_to_ly);
                assert!(o[0].hypot(o[1]) <= DISK_ENDS * m.disk_ly, "{o:?}");
                assert!(o[2].abs() <= 21.0 * DISK_THICK * m.disk_ly, "{o:?}");
            }
            // Different stars sit in different cells; some cells are empty.
            let cells: std::collections::BTreeSet<u64> = (0..2000).map(|s| m.cell(s)).collect();
            assert_eq!(cells.len(), 2000);
            // The galaxy has the stars its matter made; the other cells of the lattice stay empty.
            assert!(m.stars > 0 && m.stars < STAR_CELLS, "{}", m.stars);
            let full = (0..40_000u64).filter(|c| m.star(*c).is_some()).count() as f64;
            let due = 40_000.0 * m.stars as f64 / STAR_CELLS as f64;
            assert!(
                (full - due).abs() <= 4.0 * due.sqrt() + 1.0,
                "{full} of {due}"
            );
        }
    }

    #[test]
    fn positions_are_exact_sums() {
        let a = [3u64, 1, 2, 5, 1];
        let p = position(S, &a);
        let mut sum = [0i128; 3];
        for d in 1..=5 {
            for (axis, s) in sum.iter_mut().enumerate() {
                *s += offset_units(S, &a[..d], axis);
            }
        }
        assert_eq!(p.units, sum);
        // Superclusters lie on their lattice: number 3 is three cubes further along x than number 0.
        assert_eq!(
            position(S, &[3]).minus(position(S, &[0])),
            [3 * spans()[0], 0, 0]
        );
        // Sub-planet levels share the planet's position.
        assert_eq!(position(S, &[3, 1, 2, 5, 1, 7, 2]), p);
        let back: CosmicPos = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn distance_has_no_cancellation() {
        // Two planets of one star far from the origin: at most 2 * sqrt(3) * 1e-3 ly apart.
        let far = [9_999_999u64, 99, 999, 5];
        let d = distance_ly(
            S,
            &[far[0], far[1], far[2], far[3], 0],
            &[far[0], far[1], far[2], far[3], 1],
        );
        assert!(d > 0.0 && d <= 2.0 * 3f64.sqrt() * 1e-3, "{d}");
        // The same through absolute positions (exact in fixed point).
        let pa = position(S, &[far[0], far[1], far[2], far[3], 0]);
        let pb = position(S, &[far[0], far[1], far[2], far[3], 1]);
        assert_eq!(pa.distance_ly(pb), d);
        // A planet is within 1e-3 ly (per axis) of its own star.
        assert!(distance_ly(S, &far, &[far[0], far[1], far[2], far[3], 0]) <= 3f64.sqrt() * 1e-3);
        assert_eq!(distance_ly(S, &far, &far), 0.0);
        assert_eq!(common(&[1, 2, 3], &[1, 2, 4, 5]), 2);
        // Symmetric.
        let (x, y) = ([1u64, 2, 3, 4], [1u64, 2, 9, 4]);
        assert_eq!(distance_ly(S, &x, &y), distance_ly(S, &y, &x));
    }

    #[test]
    fn planet_ids_and_first_world() {
        let mut ids = std::collections::BTreeSet::new();
        for seed in 0..30u64 {
            let s = WorldSeed(seed);
            let p = first_path(s);
            assert!(validate(s, &p).is_ok());
            assert_eq!(p, first_path(s));
            let id = planet_id(s, &p);
            assert!(id.0 < (1 << 63));
            ids.insert(id);
        }
        assert_eq!(ids.len(), 30);
        assert_ne!(
            planet_id(S, &[0, 0, 0, 0, 0]),
            planet_id(S, &[0, 0, 0, 0, 1])
        );
        assert_ne!(
            planet_id(S, &[0, 0, 0, 0, 0]),
            planet_id(WorldSeed(8), &[0, 0, 0, 0, 0])
        );
    }

    #[test]
    fn neighbours() {
        let sys = [1u64, 2, 3, 4242];
        let near = stars_within(S, sys, 60.0).unwrap();
        // As many as the disk holds there: thinner outwards and upwards by its length and its thickness.
        let map = StarMap::new(S, [1, 2, 3]).unwrap();
        let o = map.star_offset_units(4242).map(units_to_ly);
        let (len, thick) = (map.disk_ly, DISK_THICK * map.disk_ly);
        let out = (-o[0].hypot(o[1]) / len - o[2].abs() / thick).exp();
        let density = map.stars as f64 * out / (4.0 * std::f64::consts::PI * len * len * thick);
        let due = density * 4.0 / 3.0 * std::f64::consts::PI * 60f64.powi(3);
        assert!(due > 100.0, "{due}");
        assert!(
            (near.len() as f64 / due - 1.0).abs() < 0.15,
            "{} of {due}",
            near.len()
        );
        assert!(near.windows(2).all(|w| w[0].gap_ly <= w[1].gap_ly));
        assert!(near
            .iter()
            .all(|n| n.gap_ly <= 60.0 && n.system[3] != 4242 && n.system[3] < STARS));
        for n in near.iter().take(5) {
            let d = distance_ly(S, &sys, &n.system);
            assert!((d - n.gap_ly).abs() < 1e-9);
        }
        let small = stars_within(S, sys, 30.0).unwrap();
        assert_eq!(
            small,
            near.iter()
                .filter(|n| n.gap_ly <= 30.0)
                .cloned()
                .collect::<Vec<_>>()
        );
        assert!(stars_within(S, sys, 0.0).is_err());
        assert!(stars_within(S, sys, 1e4).is_err());
    }

    /// Engine goldens of the address tree (RNG_VERSION 1): they change only with the hash scheme
    /// or the fixed-point maths, and such a change must be deliberate.
    #[test]
    fn frozen_vectors() {
        // Of the tree in which superclusters stand on a lattice, galaxies are disks with the stars their matter made, and a star has
        // the planets of its disk. The number of a planet hangs on its path alone and never changed.
        assert_eq!(
            first_path(WorldSeed(0)),
            [6_762_375, 63, 952, 45_139_836_227, 5]
        );
        assert_eq!(
            first_path(WorldSeed(7)),
            [7_640_566, 98, 764, 132_043_614_236, 3]
        );
        assert_eq!(
            first_path(WorldSeed(42)),
            [191_226, 52, 522, 26_345_578_877, 8]
        );
        let m = StarMap::new(S, [0, 0, 0]).unwrap();
        assert_eq!(
            (m.a, m.b, m.inv),
            (717_482_276_243, 265_849_742_355, 313_367_294_107)
        );
        assert_eq!(
            m.star_offset_units(0),
            [-2_759_082_761, 44_105_135, -217_462_574]
        );
        assert_eq!(
            position(S, &[0]).units,
            [
                -46_915_709_418_402_588,
                -46_915_709_418_402_588,
                -46_915_709_418_402_588
            ]
        );
        assert_eq!(
            position(S, &[0, 1]).units,
            [
                -46_770_907_901_394_957,
                -46_929_353_252_426_327,
                -47_079_153_506_385_016
            ]
        );
        assert_eq!(
            distance_ly(S, &[0, 1, 2, 3, 0], &[0, 1, 2, 3, 1]).to_bits(),
            4_563_047_943_196_369_194
        );
        assert_eq!(planet_id(S, &[0, 1, 2, 3, 0]).0, 1_268_408_455_781_236_831);
    }
}
