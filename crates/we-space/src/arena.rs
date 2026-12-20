//! Arena geometry of a scene (s09 3.10): distances, compass bearings, view sectors, reach, occupancy, line
//! of sight, bounded stepping with obstacle and body checks, threat-weighted fleeing, and \[NEW\] arena
//! templates instantiated from a place of the graph.
//!
//! The contract arena keeps actors as a vector; this module keeps it sorted by id and mutates in place
//! inside a tick (snapshot by clone, s09 2.5).

use crate::consts::anthro::{body_radius_m, chest_depth_m, ADULT_HEIGHT_M};
use crate::consts::{EPS, FRONT_HALF_DEG, REAR_FROM_DEG, SIZE_M, VIEW_HALF_DEG};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::arena::{Arena, Exit, Pos, Rect};
use we_contracts::keys::ExitId;
use we_contracts::scales::{ArenaPosture, LinkKind, PlaceKind};
use we_contracts::space::{Place, PlaceGraph};
use we_core::geo::Xy;
use we_core::id::{ActorId, ItemId, PlaceId};
use we_core::math;
use we_core::rng::Stream;
use we_core::units::Compass;

/// Heights of actors, m (absent = ADULT_HEIGHT_M).
pub type Heights = BTreeMap<ActorId, f64>;

pub fn height_of(h: &Heights, id: ActorId) -> f64 {
    h.get(&id).copied().filter(|x| x.is_finite() && *x > 0.0).unwrap_or(ADULT_HEIGHT_M)
}

pub fn radius_of(h: &Heights, id: ActorId) -> f64 {
    body_radius_m(height_of(h, id))
}

/// Distance between two points.
pub fn dist_xy(p: Xy, q: Xy) -> f64 {
    math::hypot(q.x - p.x, q.y - p.y)
}

/// Compass bearing p -> q in [0, 360): degrees(atan2(dx, dy)) mod 360; 0 when the points coincide.
pub fn bearing_xy(p: Xy, q: Xy) -> f64 {
    let (dx, dy) = (q.x - p.x, q.y - p.y);
    if dx == 0.0 && dy == 0.0 {
        return 0.0;
    }
    norm_deg(math::to_deg(math::atan2(dx, dy)))
}

/// Normalise to [0, 360).
pub fn norm_deg(d: f64) -> f64 {
    let r = d.rem_euclid(360.0);
    if r >= 360.0 {
        0.0
    } else {
        r
    }
}

/// Signed b - a in (-180, 180]; positive = clockwise (to the right).
pub fn angle_diff(a: f64, b: f64) -> f64 {
    let mut d = (b - a).rem_euclid(360.0);
    if d > 180.0 {
        d -= 360.0;
    }
    if d <= -180.0 {
        d += 360.0;
    }
    d
}

/// Unit heading vector (east, north) of a compass angle.
pub fn heading_vec(deg: f64) -> (f64, f64) {
    let r = math::to_rad(deg);
    (math::sin(r), math::cos(r))
}

/// Sector of a target relative to an observer's facing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sector {
    Front,
    FlankL,
    FlankR,
    Rear,
}

impl Sector {
    pub fn rel_side(self) -> we_contracts::scales::RelSide {
        use we_contracts::scales::RelSide;
        match self {
            Sector::Front => RelSide::Front,
            Sector::FlankL | Sector::FlankR => RelSide::Flank,
            Sector::Rear => RelSide::Rear,
        }
    }
}

/// Sector of a point seen from 'from' facing 'facing': coincident -> front; |d| <= 60 front; |d| > 120 rear;
/// else flank right if d > 0 else flank left.
pub fn sector_of(from: Xy, facing: f64, to: Xy) -> Sector {
    if dist_xy(from, to) <= EPS {
        return Sector::Front;
    }
    let d = angle_diff(facing, bearing_xy(from, to));
    if d.abs() <= FRONT_HALF_DEG {
        Sector::Front
    } else if d.abs() > REAR_FROM_DEG {
        Sector::Rear
    } else if d > 0.0 {
        Sector::FlankR
    } else {
        Sector::FlankL
    }
}

/// Read access to an arena.
pub struct ArenaView<'a> {
    pub a: &'a Arena,
}

impl<'a> ArenaView<'a> {
    pub fn new(a: &'a Arena) -> ArenaView<'a> {
        ArenaView { a }
    }
    pub fn pos(&self, id: ActorId) -> Option<&'a Pos> {
        self.a.actors.iter().find(|(x, _)| *x == id).map(|(_, p)| p)
    }
    /// Place of an actor (empty = the arena's place).
    pub fn place_of(&self, id: ActorId) -> Option<PlaceId> {
        self.pos(id).map(|p| p.place.unwrap_or(self.a.place))
    }
    pub fn same_place(&self, x: ActorId, y: ActorId) -> bool {
        match (self.place_of(x), self.place_of(y)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

/// Sector of a target actor relative to an observer.
pub fn rel_angle(a: &Arena, obs: ActorId, tgt: ActorId) -> Option<Sector> {
    let v = ArenaView::new(a);
    let (p, q) = (v.pos(obs)?, v.pos(tgt)?);
    Some(sector_of(p.xy(), p.facing.deg(), q.xy()))
}

/// In the field of view (coincident or |d| <= 100 deg). Light and occlusion are perception's business.
pub fn in_view(a: &Arena, obs: ActorId, tgt: ActorId) -> bool {
    let v = ArenaView::new(a);
    let (Some(p), Some(q)) = (v.pos(obs), v.pos(tgt)) else { return false };
    dist_xy(p.xy(), q.xy()) <= EPS || angle_diff(p.facing.deg(), bearing_xy(p.xy(), q.xy())).abs() <= VIEW_HALF_DEG
}

/// Reach from the attacker's centre to the target's chest surface: same place and dist <= reach +
/// chest_depth(target)/2 + EPS.
pub fn in_reach(a: &Arena, att: ActorId, tgt: ActorId, reach_m: f64, h: &Heights) -> bool {
    let v = ArenaView::new(a);
    let (Some(p), Some(q)) = (v.pos(att), v.pos(tgt)) else { return false };
    v.same_place(att, tgt) && dist_xy(p.xy(), q.xy()) <= reach_m + chest_depth_m(height_of(h, tgt)) / 2.0 + EPS
}

/// Nearest of 'ids' in the actor's place; ties to the smaller id (strictly smaller by > EPS wins).
pub fn nearest(a: &Arena, actor: ActorId, ids: &[ActorId]) -> Option<ActorId> {
    let v = ArenaView::new(a);
    let me = v.pos(actor)?;
    let mut ids: Vec<ActorId> = ids.to_vec();
    ids.sort();
    let mut best: Option<(ActorId, f64)> = None;
    for id in ids {
        if id == actor || !v.same_place(actor, id) {
            continue;
        }
        let Some(p) = v.pos(id) else { continue };
        let d = dist_xy(me.xy(), p.xy());
        if best.is_none_or(|(_, bd)| d < bd - EPS) {
            best = Some((id, d));
        }
    }
    best.map(|b| b.0)
}

pub fn in_bounds(a: &Arena, p: Xy) -> bool {
    a.bounds.contains(p)
}

pub fn clamp_bounds(a: &Arena, p: Xy) -> Xy {
    Xy::new(p.x.clamp(a.bounds.x0, a.bounds.x1), p.y.clamp(a.bounds.y0, a.bounds.y1))
}

fn grown(r: &Rect, pad: f64) -> Rect {
    Rect::new(r.x0 - pad, r.y0 - pad, r.x1 + pad, r.y1 + pad)
}

fn strictly_inside(r: &Rect, p: Xy) -> bool {
    p.x > r.x0 && p.x < r.x1 && p.y > r.y0 && p.y < r.y1
}

/// Inside any obstacle grown by 'pad'.
pub fn blocked(a: &Arena, p: Xy, pad: f64) -> bool {
    a.obstacles.iter().any(|o| strictly_inside(&grown(o, pad), p))
}

/// Liang-Barsky: does the segment p -> q pass through the open interior of the rectangle?
pub fn segment_hits_rect(p: Xy, q: Xy, r: &Rect) -> bool {
    let (dx, dy) = (q.x - p.x, q.y - p.y);
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    for (pi, qi) in [(-dx, p.x - r.x0), (dx, r.x1 - p.x), (-dy, p.y - r.y0), (dy, r.y1 - p.y)] {
        if pi == 0.0 {
            if qi <= 0.0 {
                return false;
            }
        } else {
            let t = qi / pi;
            if pi < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 >= t1 {
                return false;
            }
        }
    }
    t1 - t0 > EPS
}

/// The first actor (by id) in the arena's place whose body overlaps a body of width 'body_w' at p:
/// dist < w/2 + body_radius - EPS. Lying bodies still occupy the floor.
pub fn occupied(a: &Arena, p: Xy, body_w: f64, ignore: &[ActorId], h: &Heights) -> Option<ActorId> {
    let v = ArenaView::new(a);
    let mut ids = a.ids();
    ids.sort();
    ids.into_iter().filter(|id| !ignore.contains(id)).find(|id| {
        v.place_of(*id) == Some(a.place) && v.pos(*id).is_some_and(|q| dist_xy(p, q.xy()) < body_w / 2.0 + radius_of(h, *id) - EPS)
    })
}

/// Distance of point c from the segment p -> q.
pub fn point_segment_dist(c: Xy, p: Xy, q: Xy) -> f64 {
    let (dx, dy) = (q.x - p.x, q.y - p.y);
    let l2 = dx * dx + dy * dy;
    if l2 <= 0.0 {
        return dist_xy(c, p);
    }
    let t = (((c.x - p.x) * dx + (c.y - p.y) * dy) / l2).clamp(0.0, 1.0);
    dist_xy(c, Xy::new(p.x + t * dx, p.y + t * dy))
}

/// Line of sight / fire p -> q: no obstacle crossed; with 'others', no third body (not an endpoint actor,
/// not lying, under or swimming, not coincident with an endpoint) within its body radius of the segment.
pub fn line_clear(a: &Arena, p: Xy, q: Xy, others: bool, ends: &[ActorId], h: &Heights) -> bool {
    if a.obstacles.iter().any(|o| segment_hits_rect(p, q, o)) {
        return false;
    }
    if !others {
        return true;
    }
    let v = ArenaView::new(a);
    !a.actors.iter().any(|(id, pos)| {
        !ends.contains(id)
            && v.place_of(*id) == Some(a.place)
            && !matches!(pos.posture, ArenaPosture::Lie | ArenaPosture::Under | ArenaPosture::Swim)
            && dist_xy(pos.xy(), p) > EPS
            && dist_xy(pos.xy(), q) > EPS
            && point_segment_dist(pos.xy(), p, q) < radius_of(h, *id)
    })
}

/// Step toward a target: go = clamp(d - stop_at, 0, max_m); facing toward the target.
pub fn step_toward(from: Xy, target: Xy, max_m: f64, stop_at: f64, facing: f64) -> (Xy, f64) {
    let d = dist_xy(from, target);
    if d <= EPS {
        return (from, facing);
    }
    let go = (d - stop_at).clamp(0.0, max_m.max(0.0));
    let (ux, uy) = ((target.x - from.x) / d, (target.y - from.y) / d);
    (Xy::new(from.x + ux * go, from.y + uy * go), bearing_xy(from, target))
}

/// Step away from a threat point by the full max_m (coincident -> opposite of facing); facing = travel.
pub fn step_away(from: Xy, threat: Xy, max_m: f64, facing: f64) -> (Xy, f64) {
    let d = dist_xy(from, threat);
    let (ux, uy) = if d <= EPS {
        let (hx, hy) = heading_vec(facing);
        (-hx, -hy)
    } else {
        ((from.x - threat.x) / d, (from.y - threat.y) / d)
    };
    let to = Xy::new(from.x + ux * max_m, from.y + uy * max_m);
    (to, bearing_xy(from, to))
}

/// Threat centre: weights 1 / max(dist, 0.1) (closer threats pull more). None without threats.
pub fn threat_center(a: &Arena, from: Xy, ids: &[ActorId]) -> Option<Xy> {
    let v = ArenaView::new(a);
    let mut ids = ids.to_vec();
    ids.sort();
    let (mut sx, mut sy, mut sw) = (0.0, 0.0, 0.0);
    for id in ids {
        if let Some(p) = v.pos(id) {
            let w = 1.0 / dist_xy(from, p.xy()).max(0.1);
            sx += w * p.x;
            sy += w * p.y;
            sw += w;
        }
    }
    (sw > 0.0).then(|| Xy::new(sx / sw, sy / sw))
}

/// Actors of the same place within a radius, sorted by (distance, id).
pub fn within(a: &Arena, id: ActorId, radius: f64) -> Vec<(ActorId, f64)> {
    let v = ArenaView::new(a);
    let Some(me) = v.pos(id) else { return vec![] };
    if crate::spatial::use_index(a) {
        return crate::spatial::within_indexed(&crate::spatial::SpatialIndex::build(a), a, id, radius);
    }
    let mut out: Vec<(ActorId, f64)> = a.actors.iter().filter(|(o, _)| *o != id && v.same_place(id, *o)).map(|(o, p)| (*o, dist_xy(me.xy(), p.xy()))).filter(|(_, d)| *d <= radius + EPS).collect();
    out.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
    out
}

/// Scene metres of an arena point and back.
pub fn to_scene(a: &Arena, p: Xy) -> Xy {
    a.scene_point(p)
}
pub fn from_scene(a: &Arena, p: Xy) -> Xy {
    Xy::new(p.x - a.origin.x, p.y - a.origin.y)
}

/// Where to move.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveGoal {
    Toward(ActorId),
    Away(Vec<ActorId>),
    To(Xy),
}

/// Result of a bounded move.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveResult {
    pub from: Xy,
    pub to: Xy,
    pub moved_m: f64,
    pub facing: f64,
}

fn path_free(a: &Arena, from: Xy, to: Xy, pad: f64) -> bool {
    !blocked(a, to, pad) && !a.obstacles.iter().any(|o| segment_hits_rect(from, to, &grown(o, pad)))
}

fn lerp(p: Xy, q: Xy, t: f64) -> Xy {
    Xy::new(p.x + (q.x - p.x) * t, p.y + (q.y - p.y) * t)
}

/// Clamp to bounds, then cut back to the last free point before obstacles (grown by pad) by 30-step
/// bisection on the segment.
pub fn free_end(a: &Arena, from: Xy, to: Xy, pad: f64) -> Xy {
    let end = clamp_bounds(a, to);
    if path_free(a, from, end, pad) {
        return end;
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..30 {
        let mid = 0.5 * (lo + hi);
        if path_free(a, from, lerp(from, end, mid), pad) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lerp(from, end, lo)
}

/// Move an actor at most max_m toward / away from / to a goal (s09 3.10 move). Never leaves the bounds,
/// never ends inside an obstacle grown by the body radius, never ends overlapping another body (I6).
pub fn move_actor(a: &mut Arena, id: ActorId, max_m: f64, goal: &MoveGoal, keep_facing: bool, h: &Heights) -> Option<MoveResult> {
    let v = ArenaView::new(a);
    let me = v.pos(id)?.clone();
    let from = me.xy();
    let r = radius_of(h, id);
    let (target, facing) = match goal {
        MoveGoal::Toward(t) => {
            let q = v.pos(*t)?.xy();
            step_toward(from, q, max_m, r + radius_of(h, *t), me.facing.deg())
        }
        MoveGoal::Away(ids) => match threat_center(a, from, ids) {
            Some(c) => step_away(from, c, max_m, me.facing.deg()),
            None => (from, me.facing.deg()),
        },
        MoveGoal::To(p) => step_toward(from, *p, max_m, 0.0, me.facing.deg()),
    };
    let mut end = free_end(a, from, target, r);
    let blocker = |p: Xy| {
        a.actors.iter().any(|(o, q)| *o != id && ArenaView::new(a).same_place(id, *o) && dist_xy(p, q.xy()) < r + radius_of(h, *o) - EPS)
    };
    if blocker(end) {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..30 {
            let mid = 0.5 * (lo + hi);
            if blocker(lerp(from, end, mid)) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        end = lerp(from, end, lo);
    }
    let new_facing = if keep_facing { me.facing.deg() } else { facing };
    set_pos(a, id, end, Some(new_facing));
    Some(MoveResult { from, to: end, moved_m: dist_xy(from, end), facing: new_facing })
}

fn set_pos(a: &mut Arena, id: ActorId, p: Xy, facing: Option<f64>) {
    if let Some((_, pos)) = a.actors.iter_mut().find(|(x, _)| *x == id) {
        pos.x = p.x;
        pos.y = p.y;
        if let Some(f) = facing {
            pos.facing = Compass::new(f);
        }
    }
}

/// Put an actor on the arena (replacing an old position); actors stay sorted by id.
pub fn place_actor(a: &mut Arena, id: ActorId, pos: Pos) {
    a.actors.retain(|(x, _)| *x != id);
    let i = a.actors.partition_point(|(x, _)| *x < id);
    a.actors.insert(i, (id, pos));
}

pub fn remove_actor(a: &mut Arena, id: ActorId) -> Option<Pos> {
    let i = a.actors.iter().position(|(x, _)| *x == id)?;
    Some(a.actors.remove(i).1)
}

pub fn set_pose(a: &mut Arena, id: ActorId, posture: ArenaPosture) -> bool {
    match a.actors.iter_mut().find(|(x, _)| *x == id) {
        Some((_, p)) => {
            p.posture = posture;
            true
        }
        None => false,
    }
}

/// Face a point (no change when coincident).
pub fn face(a: &mut Arena, id: ActorId, toward: Xy) -> bool {
    match a.actors.iter_mut().find(|(x, _)| *x == id) {
        Some((_, p)) => {
            if dist_xy(p.xy(), toward) > EPS {
                p.facing = Compass::new(bearing_xy(p.xy(), toward));
            }
            true
        }
        None => false,
    }
}

pub fn put_item(a: &mut Arena, item: ItemId, p: Xy) {
    a.items.retain(|(x, _)| *x != item);
    let i = a.items.partition_point(|(x, _)| *x < item);
    a.items.insert(i, (item, p));
}

pub fn take_item(a: &mut Arena, item: ItemId) -> Option<Xy> {
    let i = a.items.iter().position(|(x, _)| *x == item)?;
    Some(a.items.remove(i).1)
}

// ---------------------------------------------------------------- templates [NEW]

/// \[NEW\] Street arena, m (10 m wide, 100 m long).
pub const STREET_W_M: f64 = 10.0;
pub const STREET_L_M: f64 = 100.0;
/// \[NEW\] Stems per hectare of an arena forest when the place has no hide count [unverified].
pub const ARENA_STEMS_HA: f64 = 80.0;
/// Cap of instantiated stems (performance).
pub const MAX_STEMS: usize = 2000;

/// \[NEW\] Instantiate the arena of a place deterministically (s09 8 hierarchical graph): rooms and other
/// places as squares of side sqrt(area) (default 10 m), streets 10 x 100 m, forests and fields the full
/// 410 m plot; exits on the walls, one per link in link order (spread around the perimeter); forests get
/// Poisson stems of 0.4 m as obstacles, drawn from 'rng'.
pub fn arena_for_place(g: &PlaceGraph, place: &Place, origin: Xy, rng: Stream) -> Arena {
    let (w, h) = match place.kind {
        PlaceKind::Street => (STREET_W_M, STREET_L_M),
        PlaceKind::Forest | PlaceKind::Field => (SIZE_M, SIZE_M),
        _ => {
            let s = place.area_m2.filter(|a| *a > 0.0).map_or(10.0, f64::sqrt);
            (s, s)
        }
    };
    let bounds = Rect::new(0.0, 0.0, w, h);
    let links: Vec<_> = g.links.iter().filter(|l| l.a == place.id || l.b == place.id).collect();
    let n = links.len().max(1) as f64;
    let perim = 2.0 * (w + h);
    let exits: Vec<Exit> = links
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let s = perim * (i as f64 + 0.5) / n;
            let (x, y) = if s < w {
                (s, 0.0)
            } else if s < w + h {
                (w, s - w)
            } else if s < 2.0 * w + h {
                (w - (s - w - h), h)
            } else {
                (0.0, h - (s - 2.0 * w - h))
            };
            let open = l.door_id.is_none_or(|d| g.doors.iter().find(|x| x.id == d).is_none_or(|x| x.passable()));
            Exit { id: ExitId(i as u64 + 1), x, y, to_place: l.other(place.id), open, kind: l.kind }
        })
        .filter(|e| e.kind != LinkKind::Window || e.open)
        .collect();
    let mut obstacles = Vec::new();
    if place.kind == PlaceKind::Forest {
        let stems_ha = place.hide_spots.map_or(ARENA_STEMS_HA, |n| f64::from(n) / (w * h / 1e4));
        let lambda = stems_ha * w * h / 1e4;
        let mut s = rng.domain(crate::ids::DOMAIN_PICK).sub(("stems", place.id)).seq();
        let count = (s.poisson(lambda) as usize).min(MAX_STEMS);
        let r = crate::graph::STEM_D_M / 2.0;
        for _ in 0..count {
            let x = s.unit() * w;
            let y = s.unit() * h;
            obstacles.push(Rect::new((x - r).max(0.0), (y - r).max(0.0), (x + r).min(w), (y + r).min(h)));
        }
    }
    Arena { place: place.id, bounds, origin, actors: vec![], items: vec![], obstacles, zones: vec![], exits }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use we_core::id::PersonId;

    pub(crate) fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    pub(crate) fn arena(actors: Vec<(ActorId, Pos)>) -> Arena {
        let mut a = Arena { place: PlaceId(1), bounds: Rect::new(0.0, 0.0, 20.0, 20.0), origin: Xy::new(0.0, 0.0), actors: vec![], items: vec![], obstacles: vec![], zones: vec![], exits: vec![] };
        for (id, pos) in actors {
            place_actor(&mut a, id, pos);
        }
        a
    }

    #[test]
    fn angles() {
        assert_eq!(bearing_xy(Xy::new(0.0, 0.0), Xy::new(1.0, 0.0)), 90.0);
        assert_eq!(angle_diff(350.0, 10.0), 20.0);
        assert_eq!(angle_diff(10.0, 190.0), 180.0, "(-180, 180]");
        assert_eq!(angle_diff(190.0, 10.0), 180.0);
        let o = Xy::new(0.0, 0.0);
        let at = |deg: f64| Xy::new(math::sin(math::to_rad(deg)), math::cos(math::to_rad(deg)));
        assert_eq!(sector_of(o, 0.0, at(60.0)), Sector::Front);
        assert_eq!(sector_of(o, 0.0, at(61.0)), Sector::FlankR);
        assert_eq!(sector_of(o, 0.0, at(-90.0)), Sector::FlankL);
        assert_eq!(sector_of(o, 0.0, at(119.9)), Sector::FlankR);
        assert_eq!(sector_of(o, 0.0, at(121.0)), Sector::Rear);
        for d in [-720.0, -1.0, 0.0, 359.9, 360.0, 1e6] {
            let b = norm_deg(d);
            assert!((0.0..360.0).contains(&b), "I7 {d}");
        }
    }

    #[test]
    fn reach_and_nearest() {
        let a = arena(vec![(p(1), Pos::at(0.0, 0.0)), (p(2), Pos::at(0.0, 1.5)), (p(3), Pos::at(1.5, 0.0))]);
        let h = Heights::new();
        assert!(in_reach(&a, p(1), p(2), 2.5, &h));
        assert!(!in_reach(&a, p(1), p(2), 0.7, &h));
        assert_eq!(nearest(&a, p(1), &[p(3), p(2)]), Some(p(2)), "ties to the smaller id");
        assert!(in_view(&a, p(1), p(2)));
        assert_eq!(within(&a, p(1), 2.0).len(), 2);
    }

    #[test]
    fn wall_and_contact() {
        let mut a = arena(vec![(p(1), Pos::at(5.0, 1.0))]);
        a.obstacles.push(Rect::new(0.0, 4.0, 20.0, 5.0));
        let h = Heights::new();
        let r = move_actor(&mut a, p(1), 10.0, &MoveGoal::To(Xy::new(5.0, 10.0)), false, &h).unwrap();
        let lim = 4.0 - body_radius_m(1.71);
        assert!(r.to.y <= lim + 1e-6 && r.to.y > lim - 1e-3, "{}", r.to.y);
        let mut b = arena(vec![(p(1), Pos::at(1.0, 1.0)), (p(2), Pos::at(1.0, 5.0))]);
        move_actor(&mut b, p(1), 10.0, &MoveGoal::Toward(p(2)), false, &h).unwrap();
        let d = dist_xy(b.pos(p(1)).unwrap().xy(), b.pos(p(2)).unwrap().xy());
        assert!((d - 0.4429).abs() < 1e-3, "{d}");
        // fleeing stays in bounds
        let mut c = arena(vec![(p(1), Pos::at(1.0, 1.0)), (p(2), Pos::at(2.0, 2.0))]);
        move_actor(&mut c, p(1), 50.0, &MoveGoal::Away(vec![p(2)]), false, &h).unwrap();
        assert!(in_bounds(&c, c.pos(p(1)).unwrap().xy()));
    }

    #[test]
    fn sight_lines() {
        let mut a = arena(vec![(p(1), Pos::at(0.0, 0.0)), (p(2), Pos::at(0.0, 5.0)), (p(3), Pos::at(0.0, 10.0))]);
        let h = Heights::new();
        assert!(!line_clear(&a, Xy::new(0.0, 0.0), Xy::new(0.0, 10.0), true, &[p(1), p(3)], &h));
        set_pose(&mut a, p(2), ArenaPosture::Lie);
        assert!(line_clear(&a, Xy::new(0.0, 0.0), Xy::new(0.0, 10.0), true, &[p(1), p(3)], &h), "lying body does not block");
        a.obstacles.push(Rect::new(-1.0, 6.0, 1.0, 7.0));
        assert!(!line_clear(&a, Xy::new(0.0, 0.0), Xy::new(0.0, 10.0), false, &[], &h));
        assert_eq!(occupied(&a, Xy::new(0.1, 5.0), 0.44, &[], &h), Some(p(2)), "lying bodies occupy floor");
    }

    #[test]
    fn templates() {
        let (g, a_id, c_id, _) = crate::graph::tests_support::two_link_graph();
        let room = g.places.iter().find(|p| p.id == c_id).unwrap();
        let ar = arena_for_place(&g, room, Xy::new(0.0, 0.0), Stream::root(we_core::id::WorldSeed(1)));
        assert_eq!(ar.exits.len(), 1);
        assert!(ar.exits.iter().all(|e| ar.bounds.contains(Xy::new(e.x, e.y))));
        let st = g.places.iter().find(|p| p.id == a_id).unwrap();
        assert_eq!(arena_for_place(&g, st, Xy::new(0.0, 0.0), Stream::root(we_core::id::WorldSeed(1))).bounds.y1, STREET_L_M);
        let mut forest = crate::graph::tests_support::plain(9, PlaceKind::Forest, Some(168_100.0));
        forest.hide_spots = Some(1344);
        let f1 = arena_for_place(&g, &forest, Xy::new(0.0, 0.0), Stream::root(we_core::id::WorldSeed(1)));
        let f2 = arena_for_place(&g, &forest, Xy::new(0.0, 0.0), Stream::root(we_core::id::WorldSeed(1)));
        assert_eq!(f1, f2);
        assert!(f1.obstacles.len() > 1000 && f1.obstacles.len() < 1700, "{}", f1.obstacles.len());
    }
}
