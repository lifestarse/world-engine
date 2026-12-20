//! Relative bearing of a percept (s08 3.14, bearing.py): twelve "clock hours" of 30 degrees grouped
//! into sectors, a vertical part, a barrier part and "near". Projects to the contracts `BearingKey`.

use serde::{Deserialize, Serialize};
use we_contracts::perception::{Barrier, Geometry, Pos3};
use we_contracts::scales::{BarrierWhere, BearingKey};
use we_core::units::Compass;

/// Half-width of the front sector, degrees.
pub const FRONT_HALF: f64 = 30.0;
/// Width of each diagonal sector, degrees.
pub const DIAG_HALF: f64 = 30.0;
/// Half-width of the back sector, degrees.
pub const BACK_HALF: f64 = 30.0;
/// Height difference read as above / below (above a ~1.7 m head), m.
pub const VERTICAL_M: f64 = 2.0;
/// Hall's personal distance, m (Hall 1966).
pub const NEAR_M: f64 = 1.22;

/// Side sector.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Front,
    FrontLeft,
    FrontRight,
    Left,
    Right,
    BackLeft,
    BackRight,
    Behind,
}

/// Vertical part.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vertical {
    Above,
    Below,
}

/// Full bearing (s08 3.14 Rust form).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bearing {
    pub through: Option<BarrierWhere>,
    pub vertical: Option<Vertical>,
    pub side: Side,
    pub near: bool,
}

impl Bearing {
    /// The single contracts key: barrier first, then vertical, then near, then the side.
    pub fn key(&self) -> BearingKey {
        if let Some(w) = self.through {
            return BearingKey::Barrier(w);
        }
        match self.vertical {
            Some(Vertical::Above) => return BearingKey::Above,
            Some(Vertical::Below) => return BearingKey::Below,
            None => {}
        }
        if self.near {
            return BearingKey::Near;
        }
        match self.side {
            Side::Front => BearingKey::Ahead,
            Side::FrontLeft => BearingKey::AheadLeft,
            Side::FrontRight => BearingKey::AheadRight,
            Side::Left => BearingKey::Left,
            Side::Right => BearingKey::Right,
            Side::BackLeft => BearingKey::BehindLeft,
            Side::BackRight => BearingKey::BehindRight,
            Side::Behind => BearingKey::Behind,
        }
    }
}

/// Relative angle of the source, degrees in (-180, 180], positive = left of the facing
/// (the s08 convention; computed from compass bearings, clockwise). Coincident points give 0.
pub fn relative_deg(geo: &dyn Geometry, obs: Pos3, facing: Compass, src: Pos3) -> f64 {
    match geo.bearing(obs, src) {
        Some(b) => -b.diff(facing),
        None => 0.0,
    }
}

/// Side sector of a relative angle (positive = left).
pub fn side_of(rel: f64) -> Side {
    let a = rel.abs();
    let left = rel > 0.0;
    if a <= FRONT_HALF {
        Side::Front
    } else if a <= FRONT_HALF + DIAG_HALF {
        if left {
            Side::FrontLeft
        } else {
            Side::FrontRight
        }
    } else if a >= 180.0 - BACK_HALF {
        Side::Behind
    } else if a >= 180.0 - BACK_HALF - DIAG_HALF {
        if left {
            Side::BackLeft
        } else {
            Side::BackRight
        }
    } else if left {
        Side::Left
    } else {
        Side::Right
    }
}

/// Bearing of a source: barrier part, vertical part, near (within `near_m` and no barrier), side.
pub fn bearing(geo: &dyn Geometry, obs: Pos3, facing: Compass, src: Pos3, barrier: Option<&Barrier>, near_m: Option<f64>) -> Bearing {
    let through = barrier.and_then(|b| b.through);
    let dz = src.z - obs.z;
    let vertical = if dz >= VERTICAL_M {
        Some(Vertical::Above)
    } else if dz <= -VERTICAL_M {
        Some(Vertical::Below)
    } else {
        None
    };
    let near = vertical.is_none() && through.is_none() && near_m.is_some_and(|n| geo.dist(obs, src) <= n);
    Bearing { through, vertical, side: side_of(relative_deg(geo, obs, facing, src)), near }
}

/// Inside the visual cone (cone >= 360 sees all around).
pub fn in_cone(rel: f64, cone_deg: f64) -> bool {
    cone_deg >= 360.0 || rel.abs() <= cone_deg / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::perception::OpenField;

    #[test]
    fn sectors() {
        let g = OpenField;
        let o = Pos3::default();
        let north = Compass::new(0.0);
        // facing north; a source to the west (x negative) is on the left
        assert_eq!(side_of(relative_deg(&g, o, north, Pos3::new(-5.0, 0.0, 0.0))), Side::Left);
        assert_eq!(side_of(relative_deg(&g, o, north, Pos3::new(5.0, 0.0, 0.0))), Side::Right);
        assert_eq!(side_of(relative_deg(&g, o, north, Pos3::new(0.0, -5.0, 0.0))), Side::Behind);
        assert_eq!(side_of(relative_deg(&g, o, north, Pos3::new(-1.0, 1.0, 0.0))), Side::FrontLeft);
        assert_eq!(side_of(relative_deg(&g, o, north, Pos3::new(1.0, -1.0, 0.0))), Side::BackRight);
        let b = bearing(&g, o, north, Pos3::new(0.0, 1.0, 0.0), None, Some(NEAR_M));
        assert_eq!(b.key(), BearingKey::Near);
        let up = bearing(&g, o, north, Pos3::new(0.0, 1.0, 3.0), None, Some(NEAR_M));
        assert_eq!(up.key(), BearingKey::Above);
        let wall = Barrier { sight_blocked: true, sound_loss_db: 30.0, smell_blocked: true, through: Some(BarrierWhere::BehindWall) };
        assert_eq!(bearing(&g, o, north, Pos3::new(0.0, 1.0, 0.0), Some(&wall), Some(NEAR_M)).key(), BearingKey::Barrier(BarrierWhere::BehindWall));
        assert!(in_cone(80.0, 180.0) && !in_cone(100.0, 180.0) && in_cone(179.0, 360.0));
    }
}
