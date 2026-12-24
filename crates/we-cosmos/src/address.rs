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
use we_contracts::world::PlanetRef;
use we_core::canon::Wide;
use we_core::id::{derive_id, PlanetId, WorldSeed};
use we_core::rng::{Domain, Stream};

/// Fan-out draws of the hashed levels.
pub const FANOUT_DOMAIN: Domain = Domain("cosmos.fanout");
/// Affine star permutation of a galaxy.
pub const STAR_MAP_DOMAIN: Domain = Domain("cosmos.star_map");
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
/// Stars per galaxy (d3).
pub const STARS: u64 = 100_000_000_000;
/// States per planet (d5).
pub const STATES: u64 = 64;
/// Places per district (d8).
pub const PLACES: u64 = 8;
/// Hashed fan-out bounds (inclusive): planets per star, cities per state, districts per city.
pub const PLANETS_RANGE: (u64, u64) = (1, 12);
pub const CITIES_RANGE: (u64, u64) = (3, 12);
pub const DISTRICTS_RANGE: (u64, u64) = (4, 20);

/// Galaxy lattice per axis; 4642^3 = 100 026 577 288 cells >= 1e11 stars (s02 2.6 STAR_GRID).
pub const STAR_GRID: u64 = 4642;
/// Cells of the lattice.
pub const STAR_CELLS: u64 = STAR_GRID * STAR_GRID * STAR_GRID;
/// Half-size of a galaxy, ly (SCALE_LY d4).
pub const GALAXY_HALF_LY: f64 = 5.0e4;
/// Edge of a lattice cell, ly: 2 * 5e4 / 4642 = 21.5424...
pub const STAR_CELL_LY: f64 = 2.0 * GALAXY_HALF_LY / STAR_GRID as f64;
/// Mean star density, stars per cubic ly: 1e11 / (1e5)^3 = 1e-4.
pub const STAR_DENSITY: f64 = 1.0e-4;
/// Supercluster i sits on x around i * 4e9 ly (SECTOR_LY).
pub const SECTOR_LY: f64 = 4.0e9;

/// Fixed-point units per light year (ARCHITECTURE.md 5.4: 1 unit = 1e-6 ly, about 0.063 AU).
pub const UNITS_PER_LY: i128 = 1_000_000;
/// Half-extent of the offset of a node of depth d inside its parent, in units (SCALE_LY d1..d5:
/// 2e9, 1e8, 5e6, 5e4, 1e-3 ly). Sub-planet levels have no cosmic offset. [NEW] The Python table
/// gave states and cities offsets of 1e-7 ly and less, which meant nothing physically: places on
/// a planet are located by the planet surface model, so their cosmic position is the planet's.
pub const SCALE_UNITS: [i128; 6] = [0, 2_000_000_000_000_000, 100_000_000_000_000, 5_000_000_000_000, 50_000_000_000, 1000];
const SECTOR_UNITS: i128 = 4_000_000_000_000_000;
const GALAXY_SPAN_UNITS: i128 = 100_000_000_000;
const FRAC_BITS: u32 = 21;

/// The path as text: components joined by "/" ("" for the root).
pub fn key(path: &[u64]) -> String {
    path.iter().map(u64::to_string).collect::<Vec<_>>().join("/")
}

/// Children of the node named by `path` (0 below places).
pub fn fanout(seed: WorldSeed, path: &[u64]) -> u64 {
    let hashed = |(lo, hi): (u64, u64)| lo + Stream::root(seed).domain(FANOUT_DOMAIN).u64(path) % (hi - lo + 1);
    match path.len() {
        0 => SUPERCLUSTERS,
        1 => CLUSTERS,
        2 => GALAXIES,
        3 => STARS,
        4 => hashed(PLANETS_RANGE),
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
            return Err(CosmosError::BadComponent { index, value, fanout: f });
        }
    }
    Ok(Path::from_slice(path))
}

/// Convert the signed components of a contract path; negatives are refused.
pub fn path_from_i64<const N: usize>(path: [i64; N]) -> CosmosResult<[u64; N]> {
    let mut out = [0u64; N];
    for (index, &v) in path.iter().enumerate() {
        out[index] = u64::try_from(v).map_err(|_| CosmosError::NegativeComponent { index, value: v })?;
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
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct StarMap {
    pub a: u64,
    pub b: u64,
    pub inv: u64,
    cells: Stream,
}

impl StarMap {
    pub fn new(seed: WorldSeed, galaxy: [u64; 3]) -> StarMap {
        let s = Stream::root(seed).domain(STAR_MAP_DOMAIN).sub(galaxy);
        let n = STAR_CELLS;
        let mut a = 1 + s.u64("a") % (n - 1);
        while gcd(a, n) != 1 {
            a = a % (n - 1) + 1;
        }
        let b = s.u64("b") % n;
        StarMap { a, b, inv: mod_inverse(a, n), cells: Stream::root(seed).domain(STAR_CELL_DOMAIN).sub(galaxy) }
    }
    /// Lattice cell of a star.
    pub fn cell(&self, star: u64) -> u64 {
        ((u128::from(self.a) * u128::from(star) + u128::from(self.b)) % u128::from(STAR_CELLS)) as u64
    }
    /// Star of a cell; None for the cells that stay empty (index >= 1e11).
    pub fn star(&self, cell: u64) -> Option<u64> {
        let n = u128::from(STAR_CELLS);
        let c = (u128::from(cell % STAR_CELLS) + n - u128::from(self.b)) % n;
        let s = (u128::from(self.inv) * c % n) as u64;
        (s < STARS).then_some(s)
    }
    /// 63 random bits of a cell: three 21-bit in-cell fractions.
    pub fn cell_bits(&self, cell: u64) -> u64 {
        self.cells.u64(cell)
    }
    /// Lattice index (x, y, z) of a cell.
    pub fn index(cell: u64) -> [u64; 3] {
        [cell % STAR_GRID, (cell / STAR_GRID) % STAR_GRID, cell / (STAR_GRID * STAR_GRID)]
    }
    /// Cell of a lattice index.
    pub fn cell_of_index(idx: [u64; 3]) -> u64 {
        idx[0] + STAR_GRID * (idx[1] + STAR_GRID * idx[2])
    }
    /// Offset of the star of `cell` from the galaxy centre along one axis, units.
    pub fn in_cell_units(&self, cell: u64, axis: usize) -> i128 {
        let idx = i128::from(StarMap::index(cell)[axis]);
        let frac = i128::from((self.cell_bits(cell) >> (FRAC_BITS * axis as u32)) & 0x1F_FFFF);
        ((idx << FRAC_BITS) + frac) * GALAXY_SPAN_UNITS / (i128::from(STAR_GRID) << FRAC_BITS) - GALAXY_SPAN_UNITS / 2
    }
    /// Offset of a star from the galaxy centre, units.
    pub fn star_offset_units(&self, star: u64) -> [i128; 3] {
        let c = self.cell(star);
        [self.in_cell_units(c, 0), self.in_cell_units(c, 1), self.in_cell_units(c, 2)]
    }
}

/// Offset of node `part` inside its parent along one axis, in units.
pub fn offset_units(seed: WorldSeed, part: &[u64], axis: usize) -> i128 {
    let d = part.len();
    if d == 0 || d > PLANET_DEPTH || axis > 2 {
        return 0;
    }
    if d == SYSTEM_DEPTH {
        let map = StarMap::new(seed, [part[0], part[1], part[2]]);
        return map.in_cell_units(map.cell(part[3]), axis);
    }
    let scale = SCALE_UNITS[d];
    let h = Stream::root(seed).domain(POS_DOMAIN).sub(part).u64(axis as u64);
    let mut v = ((u128::from(h) * (2 * scale) as u128) >> 64) as i128 - scale;
    if d == 1 && axis == 0 {
        v += i128::from(part[0]) * SECTOR_UNITS; // superclusters are strung along +x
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
        [Wide(self.units[0]), Wide(self.units[1]), Wide(self.units[2])].serialize(s)
    }
}

impl<'de> Deserialize<'de> for CosmicPos {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<CosmicPos, D::Error> {
        let [x, y, z] = <[Wide; 3]>::deserialize(d)?;
        Ok(CosmicPos { units: [x.0, y.0, z.0] })
    }
}

impl CosmicPos {
    /// Lossy light years (only for display: absolute values lose the sub-ly digits).
    pub fn to_ly(self) -> [f64; 3] {
        [units_to_ly(self.units[0]), units_to_ly(self.units[1]), units_to_ly(self.units[2])]
    }
    /// Exact difference self - other, units.
    pub fn minus(self, o: CosmicPos) -> [i128; 3] {
        [self.units[0] - o.units[0], self.units[1] - o.units[1], self.units[2] - o.units[2]]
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

/// The designated first world of a seed (s02 3.9 first_path): a keyed pick of supercluster,
/// cluster, galaxy, star and one of the star's planets.
pub fn first_path(seed: WorldSeed) -> [u64; 5] {
    let k = Stream::root(seed).domain(FIRST_WORLD_DOMAIN);
    let system = [k.u64("s") % SUPERCLUSTERS, k.u64("c") % CLUSTERS, k.u64("g") % GALAXIES, k.u64("z") % STARS];
    let p = k.u64("p") % fanout(seed, &system);
    [system[0], system[1], system[2], system[3], p]
}

/// A neighbouring star of the same galaxy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NearStar {
    pub system: [u64; 4],
    pub gap_ly: f64,
}

/// Largest radius of [`stars_within`], ly (the scan visits (2 ceil(r / 21.5) + 1)^3 cells).
pub const MAX_NEIGHBOUR_RADIUS_LY: f64 = 250.0;

/// [NEW] Stars of the same galaxy within `radius_ly` of a star, nearest first (ties by star
/// index); the star itself is not listed. The bijective lattice makes this a bounded cell scan;
/// it replaces the neighbourhood part of the dropped star-tube query (DECISIONS.md 2).
pub fn stars_within(seed: WorldSeed, system: [u64; 4], radius_ly: f64) -> CosmosResult<Vec<NearStar>> {
    if !(radius_ly > 0.0) || radius_ly > MAX_NEIGHBOUR_RADIUS_LY {
        return Err(CosmosError::BadArg("radius_ly must be in (0, 250]"));
    }
    validate(seed, &system)?;
    let galaxy = [system[0], system[1], system[2]];
    let map = StarMap::new(seed, galaxy);
    let home_cell = map.cell(system[3]);
    let home = map.star_offset_units(system[3]);
    let idx = StarMap::index(home_cell);
    let reach = (radius_ly / STAR_CELL_LY).ceil() as i64;
    let g = STAR_GRID as i64;
    let mut out = Vec::new();
    for dz in -reach..=reach {
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let (x, y, z) = (idx[0] as i64 + dx, idx[1] as i64 + dy, idx[2] as i64 + dz);
                if x < 0 || y < 0 || z < 0 || x >= g || y >= g || z >= g {
                    continue;
                }
                let cell = StarMap::cell_of_index([x as u64, y as u64, z as u64]);
                if cell == home_cell {
                    continue;
                }
                let Some(star) = map.star(cell) else { continue };
                let p = [map.in_cell_units(cell, 0), map.in_cell_units(cell, 1), map.in_cell_units(cell, 2)];
                let gap = norm_ly([p[0] - home[0], p[1] - home[1], p[2] - home[2]]);
                if gap <= radius_ly {
                    out.push(NearStar { system: [galaxy[0], galaxy[1], galaxy[2], star], gap_ly: gap });
                }
            }
        }
    }
    out.sort_by(|a, b| a.gap_ly.total_cmp(&b.gap_ly).then(a.system[3].cmp(&b.system[3])));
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
        assert_eq!(fanout(S, &[1, 2, 3]), 100_000_000_000);
        assert_eq!(fanout(S, &[0; 5]), 64);
        assert_eq!(fanout(S, &[0; 8]), 8);
        assert_eq!(fanout(S, &[0; 9]), 0);
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..400u64 {
            let p = fanout(S, &[0, 0, 0, i]);
            assert!((1..=12).contains(&p));
            seen.insert(p);
            assert!((3..=12).contains(&fanout(S, &[0, 0, 0, 0, 0, i % 64])));
            assert!((4..=20).contains(&fanout(S, &[0, 0, 0, 0, 0, 0, i % 3])));
            assert_eq!(p, fanout(S, &[0, 0, 0, i]));
        }
        assert_eq!(seen.len(), 12, "every planet count occurs");
        assert_ne!((0..50u64).map(|i| fanout(S, &[0, 0, 0, i])).collect::<Vec<_>>(), (0..50u64).map(|i| fanout(WorldSeed(8), &[0, 0, 0, i])).collect::<Vec<_>>());
    }

    #[test]
    fn validation() {
        assert!(validate(S, &[]).is_ok());
        assert!(validate(S, &[9_999_999, 99, 999, 99_999_999_999]).is_ok());
        assert!(matches!(validate(S, &[10_000_000]), Err(CosmosError::BadComponent { index: 0, .. })));
        assert!(matches!(validate(S, &[0, 0, 0, STARS]), Err(CosmosError::BadComponent { index: 3, .. })));
        let n = fanout(S, &[0, 0, 0, 5]);
        assert!(validate(S, &[0, 0, 0, 5, n - 1]).is_ok());
        assert!(validate(S, &[0, 0, 0, 5, n]).is_err());
        assert!(matches!(validate(S, &[0; 10]), Err(CosmosError::PathTooLong(10))));
        assert_eq!(path_from_i64([0, -1, 0]), Err(CosmosError::NegativeComponent { index: 1, value: -1 }));
        assert_eq!(path_to_i64(path_from_i64([3, 4, 5]).unwrap()), [3, 4, 5]);
        assert_eq!(key(&[4, 70, 868]), "4/70/868");
        assert_eq!(key(&[]), "");
    }

    #[test]
    fn star_map_is_a_bijection() {
        for galaxy in [[0, 0, 0], [5, 6, 7]] {
            let m = StarMap::new(S, galaxy);
            assert_eq!(gcd(m.a, STAR_CELLS), 1);
            assert_eq!((u128::from(m.a) * u128::from(m.inv)) % u128::from(STAR_CELLS), 1);
            for star in [0, 1, 2, 12345, STARS - 1, 77_777_777_777] {
                let c = m.cell(star);
                assert!(c < STAR_CELLS);
                assert_eq!(m.star(c), Some(star));
                for (axis, o) in m.star_offset_units(star).iter().enumerate() {
                    assert!(o.abs() <= GALAXY_SPAN_UNITS / 2, "axis {axis}");
                }
            }
            // Different stars sit in different cells; some cells are empty.
            let cells: std::collections::BTreeSet<u64> = (0..2000).map(|s| m.cell(s)).collect();
            assert_eq!(cells.len(), 2000);
            let empty = (0..40_000u64).filter(|c| m.star(*c).is_none()).count();
            assert!(empty > 0 && empty < 200, "about 0.027 % of the cells are empty: {empty}");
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
        // Supercluster 3 sits around x = 3 * 4e9 ly.
        let sc = position(S, &[3]).to_ly();
        assert!((sc[0] - 3.0 * SECTOR_LY).abs() <= 2.0e9 && sc[1].abs() <= 2.0e9);
        // Sub-planet levels share the planet's position.
        assert_eq!(position(S, &[3, 1, 2, 5, 1, 7, 2]), p);
        let back: CosmicPos = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn distance_has_no_cancellation() {
        // Two planets of one star far from the origin: at most 2 * sqrt(3) * 1e-3 ly apart.
        let far = [9_999_999u64, 99, 999, 5];
        let d = distance_ly(S, &[far[0], far[1], far[2], far[3], 0], &[far[0], far[1], far[2], far[3], 1]);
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
        assert_ne!(planet_id(S, &[0, 0, 0, 0, 0]), planet_id(S, &[0, 0, 0, 0, 1]));
        assert_ne!(planet_id(S, &[0, 0, 0, 0, 0]), planet_id(WorldSeed(8), &[0, 0, 0, 0, 0]));
    }

    #[test]
    fn neighbours() {
        let sys = [1u64, 2, 3, 4242];
        let near = stars_within(S, sys, 60.0).unwrap();
        // Density 1e-4 per ly^3: a 60 ly ball holds about 90 stars.
        assert!(near.len() > 40 && near.len() < 160, "{}", near.len());
        assert!(near.windows(2).all(|w| w[0].gap_ly <= w[1].gap_ly));
        assert!(near.iter().all(|n| n.gap_ly <= 60.0 && n.system[3] != 4242 && n.system[3] < STARS));
        for n in near.iter().take(5) {
            let d = distance_ly(S, &sys, &n.system);
            assert!((d - n.gap_ly).abs() < 1e-9);
        }
        let small = stars_within(S, sys, 30.0).unwrap();
        assert_eq!(small, near.iter().filter(|n| n.gap_ly <= 30.0).cloned().collect::<Vec<_>>());
        assert!(stars_within(S, sys, 0.0).is_err());
        assert!(stars_within(S, sys, 1e4).is_err());
    }

    /// Engine goldens of the address tree (RNG_VERSION 1): they change only with the hash scheme
    /// or the fixed-point maths, and such a change must be deliberate.
    #[test]
    fn frozen_vectors() {
        assert_eq!(first_path(WorldSeed(0)), [4_656_103, 93, 817, 55_312_286_411, 4]);
        assert_eq!(first_path(WorldSeed(7)), [879_543, 10, 692, 31_741_043_396, 0]);
        assert_eq!(first_path(WorldSeed(42)), [7_369_511, 16, 527, 97_795_442_831, 2]);
        let m = StarMap::new(S, [0, 0, 0]);
        assert_eq!((m.a, m.b, m.inv), (19_639_246_815, 57_039_113_155, 46_973_577_839));
        assert_eq!(m.star_offset_units(0), [43_171_198_334, -44_789_966_342, 7_029_294_228]);
        assert_eq!(position(S, &[0]).units, [-1_080_100_483_321_573, 120_173_920_887_629, -635_815_092_298_253]);
        assert_eq!(position(S, &[0, 1]).units, [-1_004_165_849_628_341, 113_019_026_656_035, -721_525_982_672_530]);
        assert_eq!(distance_ly(S, &[0, 1, 2, 3, 0], &[0, 1, 2, 3, 1]).to_bits(), 4_563_047_943_196_369_194);
        assert_eq!(planet_id(S, &[0, 1, 2, 3, 0]).0, 1_268_408_455_781_236_831);
    }
}
