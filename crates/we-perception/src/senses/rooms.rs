//! Room barriers (s08 3.19, rooms.py): a rectangle with walls and an optional door.

use crate::error::{PResult, PerceptionError};
use serde::{Deserialize, Serialize};
use we_contracts::perception::{Barrier, Geometry, PerceptionField, Pos3};
use we_contracts::scales::BarrierWhere;
use we_core::geo::Xy;

/// An axis-aligned room (x0, y0) - (x1, y1).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Room {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Room {
    /// Inclusive inside test.
    pub fn inside(&self, p: Xy) -> bool {
        let (lx, hx) = (self.x0.min(self.x1), self.x0.max(self.x1));
        let (ly, hy) = (self.y0.min(self.y1), self.y0.max(self.y1));
        p.x >= lx && p.x <= hx && p.y >= ly && p.y <= hy
    }
}

/// A door in a wall (losses and widths come from the space subsystem).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Door {
    pub at: Xy,
    pub width_m: Option<f64>,
    pub closed: bool,
    pub loss_db: f64,
}

/// Barrier function of one room.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomBarriers {
    pub room: Room,
    pub door: Option<Door>,
    pub wall_loss_db: f64,
}

/// Build the barrier function; a door without a width is an error.
pub fn room_barriers(room: Room, door: Option<Door>, wall_loss_db: f64) -> PResult<RoomBarriers> {
    if let Some(d) = door {
        if d.width_m.is_none_or(|w| !(w > 0.0)) {
            return Err(PerceptionError::DoorWithoutWidth);
        }
    }
    Ok(RoomBarriers { room, door, wall_loss_db })
}

pub(crate) fn seg_hit(a: Xy, b: Xy, c: Xy, d: Xy) -> Option<f64> {
    let r = (b.x - a.x, b.y - a.y);
    let s = (d.x - c.x, d.y - c.y);
    let den = r.0 * s.1 - r.1 * s.0;
    if den == 0.0 {
        return None;
    }
    let t = ((c.x - a.x) * s.1 - (c.y - a.y) * s.0) / den;
    let u = ((c.x - a.x) * r.1 - (c.y - a.y) * r.0) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
}

impl RoomBarriers {
    /// Barrier between two points: None if both are on the same side; else the first wall crossing,
    /// an open door (None), a closed door or a wall.
    pub fn between(&self, a: Xy, b: Xy) -> Option<Barrier> {
        if self.room.inside(a) == self.room.inside(b) {
            return None;
        }
        let r = &self.room;
        let corners = [Xy::new(r.x0, r.y0), Xy::new(r.x1, r.y0), Xy::new(r.x1, r.y1), Xy::new(r.x0, r.y1)];
        let mut best: Option<f64> = None;
        for i in 0..4 {
            if let Some(t) = seg_hit(a, b, corners[i], corners[(i + 1) % 4]) {
                best = Some(best.map_or(t, |x: f64| x.min(t)));
            }
        }
        let t = best.unwrap_or(0.0);
        let p = Xy::new(a.x + t * (b.x - a.x), a.y + t * (b.y - a.y));
        if let Some(d) = self.door {
            let half = d.width_m.unwrap_or(0.0) / 2.0;
            let dist = ((p.x - d.at.x) * (p.x - d.at.x) + (p.y - d.at.y) * (p.y - d.at.y)).sqrt();
            if dist <= half {
                return if d.closed { Some(Barrier { sight_blocked: true, sound_loss_db: d.loss_db, smell_blocked: true, through: Some(BarrierWhere::AtDoor) }) } else { None };
            }
        }
        Some(Barrier { sight_blocked: true, sound_loss_db: self.wall_loss_db, smell_blocked: true, through: Some(BarrierWhere::BehindWall) })
    }
}

impl PerceptionField for RoomBarriers {
    fn barrier(&self, a: Pos3, b: Pos3) -> Option<Barrier> {
        self.between(a.xy(), b.xy())
    }
}

impl Geometry for RoomBarriers {
    fn barrier(&self, a: Pos3, b: Pos3) -> Option<Barrier> {
        self.between(a.xy(), b.xy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walls_and_doors() {
        let room = Room { x0: 0.0, y0: 0.0, x1: 4.0, y1: 4.0 };
        assert_eq!(room_barriers(room, Some(Door { at: Xy::new(4.0, 2.0), width_m: None, closed: true, loss_db: 20.0 }), 40.0), Err(PerceptionError::DoorWithoutWidth));
        let rb = room_barriers(room, Some(Door { at: Xy::new(4.0, 2.0), width_m: Some(1.0), closed: true, loss_db: 20.0 }), 40.0).unwrap();
        assert!(rb.between(Xy::new(1.0, 1.0), Xy::new(2.0, 2.0)).is_none());
        let wall = rb.between(Xy::new(2.0, 1.0), Xy::new(2.0, -3.0)).unwrap();
        assert_eq!((wall.through, wall.sound_loss_db), (Some(BarrierWhere::BehindWall), 40.0));
        let door = rb.between(Xy::new(2.0, 2.0), Xy::new(8.0, 2.0)).unwrap();
        assert_eq!(door.through, Some(BarrierWhere::AtDoor));
        let open = RoomBarriers { door: Some(Door { closed: false, ..rb.door.unwrap() }), ..rb };
        assert!(open.between(Xy::new(2.0, 2.0), Xy::new(8.0, 2.0)).is_none());
    }
}
