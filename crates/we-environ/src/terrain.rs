//! The 41 x 41 terrain patch of a scene (s10 4.1 read_ground): real terrain from the planet refined at street
//! level, or a flat fallback; streets, houses and yards laid on open land by the settlement size.

use crate::consts::{settlement_area_km2, settlement_kind, SettlementKind, Tile, AREA_KM2, GRID};
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::rng::{Domain, KeyPart, Stream};
use we_planet::{Biome, Planet, RefineLevel, RefinedPatch, WaterBody};

/// RNG domain of the terrain layout.
pub const DOMAIN_TERRAIN: Domain = Domain("environ.terrain");

/// The point a scene stands on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainPoint {
    pub lat: f64,
    pub lon: f64,
    pub land: bool,
    pub biome: Biome,
    pub t_mean_c: f64,
    /// People of the local settlement (0 = wild).
    pub local_people: i64,
}

/// The terrain patch. Rows run south -> north (row 0 is the southern edge), columns west -> east.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ground {
    pub tiles: Vec<Vec<Tile>>,
    pub biomes: Vec<Vec<Biome>>,
    /// Height of each cell over the sea, m. None on the flat fallback: nobody knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elev_m: Option<Vec<Vec<f64>>>,
    /// Where the streets run; None = nothing is laid out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streets: Option<StreetGrid>,
    pub t_c: f64,
    pub day_h: Option<f64>,
    /// True when the tiles come from the planet; false for the flat fallback.
    pub real: bool,
    pub kind: SettlementKind,
}

/// Block period in cells and built share of a settlement kind (s10 4.1 LAYOUT); None for the wild.
pub fn layout(k: SettlementKind) -> Option<(u32, f64)> {
    match k {
        SettlementKind::Wild => None,
        SettlementKind::Hamlet => Some((20, 0.08)),
        SettlementKind::Village => Some((12, 0.25)),
        SettlementKind::Town => Some((7, 0.70)),
        SettlementKind::BigCity => Some((5, 0.92)),
    }
}

/// The lines of a layout: every `period`-th column and row of the grid is a street, shifted by `dx` and `dy` cells.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreetGrid {
    pub period: usize,
    pub dx: usize,
    pub dy: usize,
}

impl StreetGrid {
    /// Does a street run along the whole column (south to north)?
    pub fn on_column(&self, x: usize) -> bool {
        (x + self.dx).is_multiple_of(self.period)
    }
    /// Does a street run along the whole row (west to east)?
    pub fn on_row(&self, y: usize) -> bool {
        (y + self.dy).is_multiple_of(self.period)
    }
}

type PatchTiles = (Vec<Vec<Tile>>, Vec<Vec<Biome>>, Vec<Vec<f64>>, f64);

fn tiles_of_patch(p: &RefinedPatch) -> Option<PatchTiles> {
    if p.samples.len() != GRID || p.samples.iter().any(|r| r.len() != GRID) {
        return None;
    }
    let mut tiles = Vec::with_capacity(GRID);
    let mut biomes = Vec::with_capacity(GRID);
    let mut elev = Vec::with_capacity(GRID);
    for row in &p.samples {
        elev.push(row.iter().map(|s| s.s.elev_m).collect());
        tiles.push(
            row.iter()
                .map(|s| match (s.s.water, s.s.land, s.s.river) {
                    (Some(WaterBody::Sea), _, _) | (_, false, _) => Tile::Sea,
                    (Some(WaterBody::Lake), _, _) => Tile::Lake,
                    (_, _, true) => Tile::River,
                    _ => Tile::Open,
                })
                .collect(),
        );
        biomes.push(row.iter().map(|s| s.s.biome).collect());
    }
    let c = GRID / 2;
    Some((tiles, biomes, elev, p.samples[c][c].s.t_mean_c))
}

/// The flat fallback: all open land or all sea, the point's biome.
pub fn flat(point: &TerrainPoint) -> Ground {
    let t = if point.land { Tile::Open } else { Tile::Sea };
    Ground {
        tiles: vec![vec![t; GRID]; GRID],
        biomes: vec![vec![point.biome; GRID]; GRID],
        elev_m: None,
        streets: None,
        t_c: point.t_mean_c,
        day_h: None,
        real: false,
        kind: SettlementKind::Wild,
    }
}

/// Lay out streets, houses and yards over the open cells. Offsets dx, dy = floor(unit * period); a cell is a
/// street on the grid lines (x+dx) % period == 0 or (y+dy) % period == 0, else a house with probability 'built',
/// else a yard. Water is never built over. Rolls: Stream domain "environ.terrain" keyed by the place key.
/// Returns the lines of the streets; None in the wild, where nothing is laid.
pub fn lay_out(
    tiles: &mut [Vec<Tile>],
    kind: SettlementKind,
    rng: Stream,
    place_key: impl KeyPart + Copy,
) -> Option<StreetGrid> {
    let s = rng.domain(DOMAIN_TERRAIN).sub(place_key);
    lay_out_with(
        tiles,
        kind,
        |axis| s.unit(("plan", axis)),
        |x, y| s.unit(("house", x, y)),
    )
}

/// The layout rule over any roll source: plan(axis) in [0,1) for "x"/"y", house(x, y) in [0,1).
pub fn lay_out_with(
    tiles: &mut [Vec<Tile>],
    kind: SettlementKind,
    plan: impl Fn(&'static str) -> f64,
    house: impl Fn(u32, u32) -> f64,
) -> Option<StreetGrid> {
    let (period, built) = layout(kind)?;
    let p = f64::from(period);
    let lines = StreetGrid {
        period: period as usize,
        dx: (plan("x") * p).floor() as usize,
        dy: (plan("y") * p).floor() as usize,
    };
    for (y, row) in tiles.iter_mut().enumerate() {
        for (x, t) in row.iter_mut().enumerate() {
            if *t != Tile::Open {
                continue;
            }
            *t = if lines.on_column(x) || lines.on_row(y) {
                Tile::Street
            } else if house(x as u32, y as u32) < built {
                Tile::House
            } else {
                Tile::Yard
            };
        }
    }
    Some(lines)
}

/// read_ground: real terrain when the planet refines to a 41 x 41 patch, else flat; then the settlement layout.
pub fn read_ground(
    point: &TerrainPoint,
    planet: Option<&Planet>,
    rng: Stream,
    place_key: impl KeyPart + Copy,
) -> Ground {
    let mut g = base_ground(point, planet);
    g.streets = lay_out(&mut g.tiles, g.kind, rng, place_key);
    g
}

/// Steps 1-2: real or flat tiles and the settlement kind, nothing built yet.
pub fn base_ground(point: &TerrainPoint, planet: Option<&Planet>) -> Ground {
    let real = planet.and_then(|pl| {
        let patch = pl
            .refine(point.lat, point.lon, RefineLevel::Street, GRID as u32)
            .ok()?;
        let (tiles, biomes, elev_m, t_c) = tiles_of_patch(&patch)?;
        let b = &pl.body;
        let day_h = b
            .solar_day_h
            .filter(|d| d.is_finite() && *d > 0.0 && !b.tidally_locked);
        Some(Ground {
            tiles,
            biomes,
            elev_m: Some(elev_m),
            streets: None,
            t_c,
            day_h,
            real: true,
            kind: SettlementKind::Wild,
        })
    });
    let mut g = real.unwrap_or_else(|| flat(point));
    g.kind = settlement_kind(point.local_people);
    g
}

impl Ground {
    /// Share of non-water cells.
    pub fn land_share(&self) -> f64 {
        let n = self
            .tiles
            .iter()
            .flatten()
            .filter(|t| !t.is_water())
            .count();
        n as f64 / (GRID * GRID) as f64
    }
    /// The tile at (x east, y north) cell indices.
    pub fn tile(&self, x: usize, y: usize) -> Option<Tile> {
        self.tiles.get(y).and_then(|r| r.get(x)).copied()
    }
    /// One text row per grid row, north at the top (Python grid codes).
    pub fn render(&self) -> String {
        self.tiles
            .iter()
            .rev()
            .map(|r| r.iter().map(|t| t.code()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// People in the scene plot: 0 if people or land share <= 0; area = max(0.1681, 0.01 people^0.77) km2;
/// min(people, round(people 0.1681 / area land_share)).
pub fn people_here(people: i64, land_share: f64) -> i64 {
    if people <= 0 || !(land_share > 0.0) {
        return 0;
    }
    let p = people as f64;
    let area = settlement_area_km2(p);
    (math::round_half_even(p * AREA_KM2 / area * land_share) as i64).min(people)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    fn pt(people: i64, land: bool) -> TerrainPoint {
        TerrainPoint {
            lat: 10.0,
            lon: 20.0,
            land,
            biome: Biome::Grassland,
            t_mean_c: 12.0,
            local_people: people,
        }
    }

    #[test]
    fn flat_and_layout() {
        let rng = Stream::root(WorldSeed(42));
        let wild = read_ground(&pt(0, true), None, rng, 7u32);
        assert!(!wild.real && wild.kind == SettlementKind::Wild);
        assert!(wild.tiles.iter().flatten().all(|t| *t == Tile::Open));
        let sea = read_ground(&pt(5000, false), None, rng, 7u32);
        assert!(
            sea.tiles.iter().flatten().all(|t| *t == Tile::Sea),
            "water is never built over"
        );
        let town = read_ground(&pt(5000, true), None, rng, 7u32);
        assert_eq!(town.kind, SettlementKind::Town);
        let n = |g: &Ground, t: Tile| g.tiles.iter().flatten().filter(|x| **x == t).count();
        assert!(n(&town, Tile::Street) > 0 && n(&town, Tile::House) > n(&town, Tile::Yard));
        assert_eq!(
            town,
            read_ground(&pt(5000, true), None, rng, 7u32),
            "deterministic"
        );
        assert_ne!(
            town.tiles,
            read_ground(&pt(5000, true), None, rng, 8u32).tiles
        );
        let hamlet = read_ground(&pt(50, true), None, rng, 7u32);
        assert!(n(&hamlet, Tile::House) < n(&hamlet, Tile::Yard));
        assert_eq!(town.render().lines().count(), GRID);
    }

    #[test]
    fn real_terrain_keeps_water() {
        let pl = we_planet::generate(1, 1, &we_planet::PlanetOverrides::default())
            .expect("default planet");
        let rng = Stream::root(WorldSeed(1));
        // find a coastal point among a few candidates
        for (lat, lon) in [
            (0.0, 0.0),
            (10.0, 30.0),
            (-20.0, 100.0),
            (40.0, -60.0),
            (60.0, 150.0),
        ] {
            let s = pl.sample(lat, lon);
            let p = TerrainPoint {
                lat,
                lon,
                land: s.land,
                biome: s.biome,
                t_mean_c: s.t_mean_c,
                local_people: 5000,
            };
            let g = read_ground(&p, Some(&pl), rng, 1u32);
            assert!(g.real);
            let patch = pl
                .refine(lat, lon, RefineLevel::Street, GRID as u32)
                .unwrap();
            for (y, row) in patch.samples.iter().enumerate() {
                for (x, s) in row.iter().enumerate() {
                    if s.s.water.is_some() || !s.s.land || s.s.river {
                        assert!(g.tiles[y][x].is_water());
                    }
                }
            }
        }
    }

    #[test]
    fn people() {
        for p in [1i64, 3, 10, 90, 1000, 10_000_000] {
            let h = people_here(p, 1.0);
            assert!(h >= 1 && h <= p, "{p} {h}");
        }
        assert_eq!(people_here(0, 1.0), 0);
        assert_eq!(people_here(10, 0.0), 0);
        assert_eq!(people_here(10, 1.0), 10);
    }
}
