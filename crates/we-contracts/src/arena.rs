//! Arena: scene plot geometry (s01 3.12). Metres, x east, y north, origin at the place corner;
//! facing by compass. An arena is replaced, never mutated.

use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::validate::{is_default, Errs, Record};
use serde::{Deserialize, Serialize};
use we_core::geo::Xy;
use we_core::units::Compass;

/// An axis-aligned rectangle with x0 <= x1, y0 <= y1.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
        Rect { x0, y0, x1, y1 }
    }
    pub fn contains(&self, p: Xy) -> bool {
        p.x >= self.x0 && p.x <= self.x1 && p.y >= self.y0 && p.y <= self.y1
    }
    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }
    pub fn height(&self) -> f64 {
        self.y1 - self.y0
    }
    pub fn errors(&self, field: &'static str) -> Vec<ContractError> {
        let mut e = Errs::new();
        for x in [self.x0, self.y0, self.x1, self.y1] {
            e.finite(field, x);
        }
        e.rule(self.x0 > self.x1 || self.y0 > self.y1, field, "x0 <= x1 and y0 <= y1");
        e.finish()
    }
}

/// Position of an actor on the arena.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pos {
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub facing: Compass,
    #[serde(default, skip_serializing_if = "is_default")]
    pub posture: ArenaPosture,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
}

impl Pos {
    pub fn at(x: f64, y: f64) -> Pos {
        Pos { x, y, facing: Compass::default(), posture: ArenaPosture::Stand, place: None }
    }
    pub fn xy(&self) -> Xy {
        Xy::new(self.x, self.y)
    }
}

/// A zone of the arena (ford, gate, wall...). Needs a rect, or a polygon of >= 3 points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    pub id: ZoneId,
    pub kind: ZoneKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub polygon: Vec<Xy>,
    /// 0 = take the smaller side of the extent.
    #[serde(default, skip_serializing_if = "is_default")]
    pub crossing_m: f64,
    /// Water depth (0 on land).
    #[serde(default, skip_serializing_if = "is_default")]
    pub depth_m: f64,
    /// The far bank, the yard behind the gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beyond: Option<Rect>,
}

impl Zone {
    /// Bounding box of the zone.
    pub fn extent(&self) -> Option<Rect> {
        if let Some(r) = self.rect {
            return Some(r);
        }
        if self.polygon.len() < 3 {
            return None;
        }
        let mut r = Rect::new(f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in &self.polygon {
            r.x0 = r.x0.min(p.x);
            r.y0 = r.y0.min(p.y);
            r.x1 = r.x1.max(p.x);
            r.y1 = r.y1.max(p.y);
        }
        Some(r)
    }
    /// Crossing length: explicit, else the smaller side of the extent.
    pub fn crossing(&self) -> f64 {
        if self.crossing_m > 0.0 {
            return self.crossing_m;
        }
        self.extent().map_or(0.0, |r| r.width().min(r.height()))
    }
    /// Point in zone (rect, or polygon by the even-odd rule).
    pub fn contains(&self, p: Xy) -> bool {
        if let Some(r) = self.rect {
            return r.contains(p);
        }
        let n = self.polygon.len();
        if n < 3 {
            return false;
        }
        let mut inside = false;
        let mut j = n - 1;
        for i in 0..n {
            let (a, b) = (self.polygon[i], self.polygon[j]);
            if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                inside = !inside;
            }
            j = i;
        }
        inside
    }
}

impl Record for Zone {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.rect.is_none() && self.polygon.len() < 3, "zone", "needs a rect or a polygon of >= 3 points");
        if let Some(r) = &self.rect {
            e.0.extend(r.errors("zone.rect"));
        }
        if let Some(r) = &self.beyond {
            e.0.extend(r.errors("zone.beyond"));
        }
        e.nonneg("zone.crossing_m", self.crossing_m);
        e.nonneg("zone.depth_m", self.depth_m);
        e.finish()
    }
}

/// An exit of the arena.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    pub id: ExitId,
    pub x: f64,
    pub y: f64,
    pub to_place: Option<PlaceId>,
    #[serde(default = "crate::validate::yes", skip_serializing_if = "crate::validate::is_true")]
    pub open: bool,
    pub kind: LinkKind,
}

/// The arena of a scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arena {
    pub place: PlaceId,
    pub bounds: Rect,
    /// Arena point (x, y) lies at scene metres (origin.x + x, origin.y + y).
    pub origin: Xy,
    pub actors: Vec<(ActorId, Pos)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<(ItemId, Xy)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub obstacles: Vec<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<Zone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<Exit>,
}

impl Arena {
    pub fn pos(&self, id: ActorId) -> Result<&Pos, ContractError> {
        self.actors.iter().find(|(a, _)| *a == id).map(|(_, p)| p).ok_or_else(|| ContractError::not_found("actor", id))
    }
    pub fn zone(&self, id: ZoneId) -> Result<&Zone, ContractError> {
        self.zones.iter().find(|z| z.id == id).ok_or_else(|| ContractError::not_found("zone", id))
    }
    pub fn exit(&self, id: ExitId) -> Result<&Exit, ContractError> {
        self.exits.iter().find(|x| x.id == id).ok_or_else(|| ContractError::not_found("exit", id))
    }
    pub fn has(&self, id: ActorId) -> bool {
        self.actors.iter().any(|(a, _)| *a == id)
    }
    pub fn ids(&self) -> Vec<ActorId> {
        self.actors.iter().map(|(a, _)| *a).collect()
    }
    /// Scene metres of an arena point.
    pub fn scene_point(&self, p: Xy) -> Xy {
        Xy::new(self.origin.x + p.x, self.origin.y + p.y)
    }
    /// Zones containing a point, in arena order.
    pub fn zones_at(&self, p: Xy) -> Vec<ZoneId> {
        self.zones.iter().filter(|z| z.contains(p)).map(|z| z.id).collect()
    }
    /// A copy with one actor moved (arenas are replaced, never mutated).
    pub fn with_pos(&self, id: ActorId, pos: Pos) -> Result<Arena, ContractError> {
        let mut a = self.clone();
        let slot = a.actors.iter_mut().find(|(x, _)| *x == id).ok_or_else(|| ContractError::not_found("actor", id))?;
        slot.1 = pos;
        Ok(a)
    }
}

impl Record for Arena {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.0.extend(self.bounds.errors("arena.bounds"));
        e.unique("arena.actors", &self.actors, |(a, _)| *a);
        e.unique("arena.zones", &self.zones, |z| z.id);
        e.unique("arena.exits", &self.exits, |x| x.id);
        for (_, p) in &self.actors {
            e.finite("arena.pos", p.x);
            e.finite("arena.pos", p.y);
        }
        for z in &self.zones {
            e.nested(z);
        }
        for o in &self.obstacles {
            e.0.extend(o.errors("arena.obstacles"));
        }
        e.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};
    use we_core::id::PersonId;

    #[test]
    fn zones() {
        let z = Zone { id: ZoneId(1), kind: ZoneKind::Ford, rect: Some(Rect::new(0.0, 0.0, 10.0, 4.0)), polygon: vec![], crossing_m: 0.0, depth_m: 0.8, beyond: None };
        assert_eq!(z.crossing(), 4.0);
        assert!(z.contains(Xy::new(5.0, 2.0)));
        let tri = Zone { id: ZoneId(2), kind: ZoneKind::Hill, rect: None, polygon: vec![Xy::new(0.0, 0.0), Xy::new(10.0, 0.0), Xy::new(0.0, 10.0)], crossing_m: 0.0, depth_m: 0.0, beyond: None };
        assert!(tri.contains(Xy::new(2.0, 2.0)) && !tri.contains(Xy::new(8.0, 8.0)));
        assert!(Zone { polygon: vec![Xy::new(0.0, 0.0)], ..tri.clone() }.check().is_err());
        assert!(Zone { rect: Some(Rect::new(1.0, 0.0, 0.0, 1.0)), ..z.clone() }.check().is_err());
    }

    #[test]
    fn arena_lookups() {
        let a = ActorId::Person(PersonId(1));
        let ar = Arena { place: PlaceId(1), bounds: Rect::new(0.0, 0.0, 40.0, 40.0), origin: Xy::new(100.0, 50.0), actors: vec![(a, Pos::at(1.0, 2.0))], items: vec![], obstacles: vec![], zones: vec![], exits: vec![] };
        assert!(ar.check().is_ok());
        assert!(ar.has(a));
        assert_eq!(ar.scene_point(Xy::new(1.0, 2.0)), Xy::new(101.0, 52.0));
        assert!(ar.pos(ActorId::Person(PersonId(2))).is_err());
        let moved = ar.with_pos(a, Pos::at(3.0, 3.0)).unwrap();
        assert_eq!(moved.pos(a).unwrap().x, 3.0);
        assert_eq!(ar.pos(a).unwrap().x, 1.0, "original untouched");
        let dup = Arena { actors: vec![(a, Pos::at(0.0, 0.0)), (a, Pos::at(1.0, 1.0))], ..ar.clone() };
        assert!(dup.check().is_err());
        assert_eq!(parse::<Arena>(&to_json(&ar).unwrap()).unwrap(), ar);
    }
}
