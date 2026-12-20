//! Shared constants of space (s09 3.0; ARCHITECTURE.md C3): grid, cell codes, media and settlement kinds.
//! Anthropometry lives in `we_checks::body_ref::anthro` and is re-exported here.

use serde::{Deserialize, Serialize};

pub use we_checks::body_ref::anthro;

/// Scene cell size, m (s09 3.0).
pub const CELL_M: f64 = 10.0;
/// Scene grid side, cells: 41 x 41 (s09 3.0, s10 2.7).
pub const GRID: usize = 41;
/// Scene side, m = CELL_M * GRID.
pub const SIZE_M: f64 = CELL_M * GRID as f64;
/// Scene area, km2 = 0.41^2 = 0.1681.
pub const AREA_KM2: f64 = 0.1681;
/// Small number of geometry (s09 3.0).
pub const EPS: f64 = 1e-9;
/// Binocular field half-angle, deg (Spector 1990).
pub const FRONT_HALF_DEG: f64 = 60.0;
/// Total horizontal field half-angle, deg (Spector 1990; Traquair).
pub const VIEW_HALF_DEG: f64 = 100.0;
/// Rear sector starts at, deg (~100 deg eye field + ~20 deg head turn).
pub const REAR_FROM_DEG: f64 = 120.0;

/// One cell code of the 41 x 41 scene grid (s09 3.0: sea `~`, lake `l`, river `r`, open `.`, street `=`,
/// house `#`, yard `_`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tile {
    Sea,
    Lake,
    River,
    Open,
    Street,
    House,
    Yard,
}

impl Tile {
    pub const ALL: [Tile; 7] = [Tile::Sea, Tile::Lake, Tile::River, Tile::Open, Tile::Street, Tile::House, Tile::Yard];
    /// The one-character code of the Python grid.
    pub fn code(self) -> char {
        match self {
            Tile::Sea => '~',
            Tile::Lake => 'l',
            Tile::River => 'r',
            Tile::Open => '.',
            Tile::Street => '=',
            Tile::House => '#',
            Tile::Yard => '_',
        }
    }
    pub fn from_code(c: char) -> Option<Tile> {
        Tile::ALL.iter().copied().find(|t| t.code() == c)
    }
    /// Water tiles: sea, lake, river.
    pub fn is_water(self) -> bool {
        matches!(self, Tile::Sea | Tile::Lake | Tile::River)
    }
    /// Whether a medium can pass this tile (MEDIA, s09 3.0).
    pub fn passable(self, m: Medium) -> bool {
        match m {
            Medium::Land => matches!(self, Tile::Open | Tile::Street | Tile::Yard | Tile::River),
            Medium::Water => matches!(self, Tile::Sea | Tile::Lake | Tile::River),
            Medium::Underground => matches!(self, Tile::Open | Tile::Street | Tile::Yard),
        }
    }
}

/// Medium a creature moves in (s10 2.7).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Medium {
    Land,
    Water,
    Underground,
}

/// Settlement size class (s09 3.0, s10 4.1).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementKind {
    Wild,
    Hamlet,
    Village,
    Town,
    BigCity,
}

/// settlement_kind(people): <= 0 Wild; < 100 Hamlet; < 2000 Village; < 100 000 Town; else BigCity.
pub fn settlement_kind(people: i64) -> SettlementKind {
    if people <= 0 {
        SettlementKind::Wild
    } else if people < 100 {
        SettlementKind::Hamlet
    } else if people < 2000 {
        SettlementKind::Village
    } else if people < 100_000 {
        SettlementKind::Town
    } else {
        SettlementKind::BigCity
    }
}

/// Settlement area, km2: max(0.1681, 0.01 people^0.77) (s10 4.1: city area grows slower than population)
/// [unverified: no source in the Python]. settlement_area_km2(10) = 0.1681 (s09 6).
pub fn settlement_area_km2(people: f64) -> f64 {
    if !(people > 0.0) || !people.is_finite() {
        return AREA_KM2;
    }
    (0.01 * we_core::math::powf(people, 0.77)).max(AREA_KM2)
}

/// Step length of a body of the given stature, m (0.415 h, Hunter et al.).
pub fn step_m(height_m: f64) -> f64 {
    anthro::step_m(height_m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_area() {
        assert_eq!(settlement_kind(0), SettlementKind::Wild);
        assert_eq!(settlement_kind(99), SettlementKind::Hamlet);
        assert_eq!(settlement_kind(100), SettlementKind::Village);
        assert_eq!(settlement_kind(1999), SettlementKind::Village);
        assert_eq!(settlement_kind(2000), SettlementKind::Town);
        assert_eq!(settlement_kind(100_000), SettlementKind::BigCity);
        assert!((settlement_area_km2(10.0) - 0.1681).abs() < 1e-12);
        assert!(settlement_area_km2(1e6) > 0.1681);
        assert!((SIZE_M - 410.0).abs() < 1e-12);
        assert!((anthro::body_radius_m(1.71) - 0.221445).abs() < 1e-9);
        assert!((step_m(1.71) - 0.70965).abs() < 1e-9);
    }

    #[test]
    fn tiles() {
        for t in Tile::ALL {
            assert_eq!(Tile::from_code(t.code()), Some(t));
        }
        assert!(Tile::River.passable(Medium::Land) && Tile::River.passable(Medium::Water));
        assert!(!Tile::River.passable(Medium::Underground));
        assert!(!Tile::House.passable(Medium::Land));
    }
}
