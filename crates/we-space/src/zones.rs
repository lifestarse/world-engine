//! Zones and objectives (s09 3.14): who holds a zone, who has taken it, contest, wading and crossings.

use crate::arena::ArenaView;
use crate::consts::EPS;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::arena::{Arena, Rect, Zone};
use we_contracts::keys::SideId;
use we_core::geo::Xy;
use we_core::id::ActorId;

/// Point in zone: a rectangle with EPS tolerance, or a polygon by the even-odd rule.
pub fn in_zone(z: &Zone, p: Xy) -> bool {
    match &z.rect {
        Some(r) => p.x >= r.x0 - EPS && p.x <= r.x1 + EPS && p.y >= r.y0 - EPS && p.y <= r.y1 + EPS,
        None => z.contains(p),
    }
}

fn in_rect(r: &Rect, p: Xy) -> bool {
    p.x >= r.x0 - EPS && p.x <= r.x1 + EPS && p.y >= r.y0 - EPS && p.y <= r.y1 + EPS
}

/// Area of a zone: rectangle, or the shoelace formula.
pub fn zone_area(z: &Zone) -> f64 {
    if let Some(r) = &z.rect {
        return r.width() * r.height();
    }
    let n = z.polygon.len();
    if n < 3 {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..n {
        let (a, b) = (z.polygon[i], z.polygon[(i + 1) % n]);
        s += a.x * b.y - b.x * a.y;
    }
    s.abs() / 2.0
}

fn group(a: &Arena, sides: &BTreeMap<ActorId, SideId>, capable: &dyn Fn(ActorId) -> bool, test: impl Fn(Xy) -> bool) -> BTreeMap<SideId, Vec<ActorId>> {
    let v = ArenaView::new(a);
    let mut out: BTreeMap<SideId, Vec<ActorId>> = BTreeMap::new();
    for (id, p) in &a.actors {
        let Some(s) = sides.get(id) else { continue };
        if v.place_of(*id) != Some(a.place) || !capable(*id) || !test(p.xy()) {
            continue;
        }
        out.entry(*s).or_default().push(*id);
    }
    for v in out.values_mut() {
        v.sort();
    }
    out
}

/// Capable actors with a side inside the zone, by side.
pub fn holders(a: &Arena, z: &Zone, sides: &BTreeMap<ActorId, SideId>, capable: &dyn Fn(ActorId) -> bool) -> BTreeMap<SideId, Vec<ActorId>> {
    group(a, sides, capable, |p| in_zone(z, p))
}

/// Capable actors in the zone's beyond rectangle, by side.
pub fn beyond_holders(a: &Arena, z: &Zone, sides: &BTreeMap<ActorId, SideId>, capable: &dyn Fn(ActorId) -> bool) -> BTreeMap<SideId, Vec<ActorId>> {
    match &z.beyond {
        Some(r) => group(a, sides, capable, |p| in_rect(r, p)),
        None => BTreeMap::new(),
    }
}

/// Who has taken the zone: winners = sides with capable members in the zone or beyond while no other side
/// has capable members in the zone; exactly one winner -> it; several and the attacker is among them with
/// members in the zone -> the attacker; else None.
pub fn taken_by(a: &Arena, z: &Zone, sides: &BTreeMap<ActorId, SideId>, capable: &dyn Fn(ActorId) -> bool, attacker: Option<SideId>) -> Option<SideId> {
    let inside = holders(a, z, sides, capable);
    let beyond = beyond_holders(a, z, sides, capable);
    let present: BTreeSet<SideId> = inside.keys().chain(beyond.keys()).copied().collect();
    let winners: Vec<SideId> = present.into_iter().filter(|s| inside.keys().all(|o| o == s)).collect();
    match winners.as_slice() {
        [w] => Some(*w),
        [] => {
            // every present side is blocked by another's presence inside: the attacker wins only if it is
            // the one side inside
            None
        }
        ws => attacker.filter(|at| ws.contains(at) && inside.contains_key(at)),
    }
}

/// More than one side holds the zone.
pub fn contested(a: &Arena, z: &Zone, sides: &BTreeMap<ActorId, SideId>, capable: &dyn Fn(ActorId) -> bool) -> bool {
    holders(a, z, sides, capable).len() > 1
}

/// Depth share of the acromion (swimming from here), xiphoid (wading speed floor) (Barela, Stolf, Duarte
/// 2006, J Electromyogr Kinesiol 16:250: ~0.4 vs ~1.2 m/s).
pub const ACROMION_SHARE: f64 = 0.818;
pub const XIPHOID_SHARE: f64 = 0.72;
/// Speed factor at chest depth.
pub const CHEST_WADE: f64 = 0.35;

/// Walking-speed factor in water of a depth: <= 0 -> 1; r = depth/h >= 0.818 -> None (swim); r <= 0.72 ->
/// 1 - 0.65 r / 0.72; else 0.35.
pub fn wading_factor(depth_m: f64, h: f64) -> Option<f64> {
    if !(depth_m > 0.0) {
        return Some(1.0);
    }
    let r = depth_m / h;
    if r >= ACROMION_SHARE {
        None
    } else if r <= XIPHOID_SHARE {
        Some(1.0 - (1.0 - CHEST_WADE) * r / XIPHOID_SHARE)
    } else {
        Some(CHEST_WADE)
    }
}

/// Seconds to cross a zone: L = crossing length; wading at speed x factor, else swimming at swim_ms; inf
/// when the speed is ~0 or there is no way across.
pub fn crossing_time_s(z: &Zone, walk_ms: f64, h: f64, swim_ms: Option<f64>) -> f64 {
    let l = z.crossing();
    let v = match wading_factor(z.depth_m, h) {
        Some(f) => walk_ms * f,
        None => swim_ms.unwrap_or(0.0),
    };
    if v <= EPS {
        f64::INFINITY
    } else {
        l / v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::tests::{arena, p};
    use we_contracts::arena::Pos;
    use we_contracts::keys::ZoneId;
    use we_contracts::scales::ZoneKind;

    fn ford() -> Zone {
        Zone { id: ZoneId(1), kind: ZoneKind::Ford, rect: Some(Rect::new(0.0, 10.0, 20.0, 20.0)), polygon: vec![], crossing_m: 0.0, depth_m: 0.6, beyond: Some(Rect::new(0.0, 20.0, 20.0, 30.0)) }
    }

    #[test]
    fn crossing() {
        assert!(crossing_time_s(&ford(), 1.3, 1.71, None) > 10.0 / 1.3);
        let deep = Zone { rect: Some(Rect::new(0.0, 0.0, 5.0, 5.0)), depth_m: 2.0, ..ford() };
        assert!(crossing_time_s(&deep, 1.3, 1.71, None).is_infinite());
        assert!((crossing_time_s(&deep, 1.3, 1.71, Some(0.5)) - 10.0).abs() < 1e-12);
        assert_eq!(wading_factor(0.72 * 1.71, 1.71), Some(1.0 - 0.65));
        assert_eq!(wading_factor(0.75 * 1.71, 1.71), Some(0.35));
        assert_eq!(zone_area(&ford()), 200.0);
    }

    #[test]
    fn taking() {
        let mut a = arena(vec![(p(1), Pos::at(5.0, 15.0)), (p(2), Pos::at(5.0, 25.0))]);
        a.bounds = Rect::new(0.0, 0.0, 40.0, 40.0);
        let (s1, s2) = (SideId(1), SideId(2));
        let sides: BTreeMap<ActorId, SideId> = [(p(1), s1), (p(2), s2)].into_iter().collect();
        let all = |_: ActorId| true;
        assert_eq!(taken_by(&a, &ford(), &sides, &all, None), Some(s1), "only s1 inside");
        assert!(!contested(&a, &ford(), &sides, &all));
        // both inside: contested, nobody takes it
        crate::arena::place_actor(&mut a, p(2), Pos::at(6.0, 15.0));
        assert!(contested(&a, &ford(), &sides, &all));
        assert_eq!(taken_by(&a, &ford(), &sides, &all, Some(s1)), None);
        // attacker inside, defender beyond -> winners {s1, s2}? defender has none inside -> both win -> attacker
        crate::arena::place_actor(&mut a, p(2), Pos::at(6.0, 25.0));
        crate::arena::place_actor(&mut a, p(3), Pos::at(7.0, 25.0));
        let sides: BTreeMap<ActorId, SideId> = [(p(1), s1), (p(2), s2), (p(3), s1)].into_iter().collect();
        assert_eq!(taken_by(&a, &ford(), &sides, &all, Some(s1)), Some(s1));
    }
}
