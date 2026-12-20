//! \[NEW\] Spatial index for arena queries (s09 section 8): a uniform grid of 1 m cells over actor
//! positions, used by occupancy, neighbour and density queries when an arena holds more than
//! [`SPATIAL_MIN_ACTORS`] actors. Results are identical to the brute-force scans (tested), so the index
//! is a pure speed-up: cells live in a `BTreeMap` and every query result is sorted, so iteration order
//! never reaches an output.

use crate::arena::{dist_xy, ArenaView};
use crate::consts::EPS;
use std::collections::BTreeMap;
use we_contracts::arena::Arena;
use we_core::geo::Xy;
use we_core::id::{ActorId, PlaceId};

/// Actor count above which arena queries go through the index (s09 section 8: "when actors > 32").
pub const SPATIAL_MIN_ACTORS: usize = 32;
/// Cell side of the index, m (s09 section 8: "uniform grid of 1 m").
pub const CELL_M: f64 = 1.0;

/// One indexed actor.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: ActorId,
    pub at: Xy,
    pub place: PlaceId,
}

/// Uniform grid over the actors of one arena snapshot. Rebuild after moves (it is a snapshot).
#[derive(Clone, Debug, Default)]
pub struct SpatialIndex {
    cell_m: f64,
    cells: BTreeMap<(i64, i64), Vec<Entry>>,
    len: usize,
}

impl SpatialIndex {
    /// Index every actor of the arena; each actor's place is its own place or the arena's.
    pub fn build(a: &Arena) -> SpatialIndex {
        SpatialIndex::build_with(a, CELL_M)
    }

    /// Index with a chosen cell side (a non-positive or non-finite side falls back to CELL_M).
    pub fn build_with(a: &Arena, cell_m: f64) -> SpatialIndex {
        let cell_m = if cell_m.is_finite() && cell_m > 0.0 { cell_m } else { CELL_M };
        let mut idx = SpatialIndex { cell_m, cells: BTreeMap::new(), len: 0 };
        for (id, p) in &a.actors {
            if !(p.x.is_finite() && p.y.is_finite()) {
                continue;
            }
            let e = Entry { id: *id, at: p.xy(), place: p.place.unwrap_or(a.place) };
            idx.cells.entry(idx.cell_of(e.at)).or_default().push(e);
            idx.len += 1;
        }
        for v in idx.cells.values_mut() {
            v.sort_by_key(|x| x.id);
        }
        idx
    }

    /// Number of indexed actors.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn cell_of(&self, p: Xy) -> (i64, i64) {
        ((p.x / self.cell_m).floor() as i64, (p.y / self.cell_m).floor() as i64)
    }

    /// Actors in a place within r (+EPS) of p, sorted by (distance, id).
    pub fn near(&self, p: Xy, r: f64, place: Option<PlaceId>) -> Vec<(ActorId, f64)> {
        if !(r.is_finite() && r >= 0.0 && p.x.is_finite() && p.y.is_finite()) {
            return vec![];
        }
        let reach = r + EPS;
        let (x0, y0) = self.cell_of(Xy::new(p.x - reach, p.y - reach));
        let (x1, y1) = self.cell_of(Xy::new(p.x + reach, p.y + reach));
        let mut out = Vec::new();
        for (_, es) in self.cells.range((x0, y0)..=(x1, y1)) {
            for e in es {
                let (cx, cy) = self.cell_of(e.at);
                if cy < y0 || cy > y1 || cx < x0 || cx > x1 {
                    continue;
                }
                if place.is_some_and(|pl| pl != e.place) {
                    continue;
                }
                let d = dist_xy(p, e.at);
                if d <= reach {
                    out.push((e.id, d));
                }
            }
        }
        out.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
        out
    }
}

/// Should queries over this arena use the index?
pub fn use_index(a: &Arena) -> bool {
    a.actors.len() > SPATIAL_MIN_ACTORS
}

/// Same-place neighbours of an actor within radius via the index, sorted by (distance, id); equals
/// arena::within.
pub fn within_indexed(idx: &SpatialIndex, a: &Arena, id: ActorId, radius: f64) -> Vec<(ActorId, f64)> {
    let v = ArenaView::new(a);
    let Some(me) = v.pos(id) else { return vec![] };
    idx.near(me.xy(), radius, v.place_of(id)).into_iter().filter(|(o, _)| *o != id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::tests::{arena, p};
    use crate::arena::within;
    use we_contracts::arena::Pos;

    fn crowd(n: u64, seed: u64) -> Arena {
        let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut next = move || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 11) as f64) / ((1u64 << 53) as f64)
        };
        arena((1..=n).map(|i| (p(i), Pos::at(next() * 20.0, next() * 20.0))).collect())
    }

    #[test]
    fn index_equals_brute_force() {
        let a = crowd(80, 7);
        assert!(use_index(&a));
        let idx = SpatialIndex::build(&a);
        assert_eq!(idx.len(), 80);
        for i in 1..=80 {
            for r in [0.0, 0.5, 1.0, 2.3, 7.0] {
                let me = a.pos(p(i)).unwrap().xy();
                let mut brute: Vec<(ActorId, f64)> = a.actors.iter().filter(|(o, _)| *o != p(i)).map(|(o, q)| (*o, dist_xy(me, q.xy()))).filter(|(_, d)| *d <= r + EPS).collect();
                brute.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
                assert_eq!(within_indexed(&idx, &a, p(i), r), brute, "actor {i} r {r}");
                assert_eq!(within(&a, p(i), r), brute);
            }
        }
    }

    #[test]
    fn negative_coords_and_bad_input() {
        let a = arena(vec![(p(1), Pos::at(-0.5, -0.5)), (p(2), Pos::at(0.4, 0.4)), (p(3), Pos::at(f64::NAN, 1.0))]);
        let idx = SpatialIndex::build(&a);
        assert_eq!(idx.len(), 2);
        let n = idx.near(Xy::new(0.0, 0.0), 1.0, None);
        assert_eq!(n.iter().map(|x| x.0).collect::<Vec<_>>(), vec![p(2), p(1)]);
        assert!(idx.near(Xy::new(0.0, 0.0), f64::NAN, None).is_empty());
        assert!(idx.near(Xy::new(0.0, 0.0), 1.0, Some(PlaceId(99))).is_empty());
    }
}
