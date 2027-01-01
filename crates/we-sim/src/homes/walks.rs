//! \[NEW\] Where on his road somebody is who walks between two places of a settlement: the roads are those of the place graph
//! in use, how far he has come follows from his trail (`WhereaboutsRegistry::walk_at`), for he walks all of it at one pace.
//! Nothing here is saved: whoever takes place graphs into use gives them (`take`), beside the plans of the villages.
use crate::oracles::{GraphRoads, RoadOracle};
use crate::state::WorldState;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use we_contracts::scales::PlaceKind;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::Instant;
use we_space::route::route;

/// The roads people walk now, and the walks that were asked for.
#[derive(Debug, Default)]
pub struct Walks {
    roads: Arc<GraphRoads>,
    known: Mutex<BTreeMap<(SiteId, PlaceId, PlaceId), Option<Arc<WalkRoad>>>>,
}

/// A place on a walk.
#[derive(Clone, Debug, PartialEq)]
struct Stop {
    place: PlaceId,
    street: bool,
    /// Its cell on the plan of the village.
    cell: Option<(i32, i32)>,
    /// So far is it from where he set out, m.
    m: f64,
}

/// A walk over the place graph: the places and how far along they come.
#[derive(Clone, Debug, PartialEq)]
pub struct WalkRoad {
    stops: Vec<Stop>,
    /// The whole way; None = some of it nobody has measured, and the distances above are estimates.
    pub metres: Option<f64>,
}

impl WalkRoad {
    /// How many of its places he has reached when so much of the way is done, 1 at least.
    fn reached(&self, done: f64) -> usize {
        let m = done * self.stops.last().map_or(0.0, |s| s.m);
        self.stops.partition_point(|s| s.m <= m).max(1)
    }

    /// The stretch of street he is on when so much of the way is done: the last one he has come to, and until he comes to the
    /// first that one. None = the way leads over no street.
    fn stretch(&self, done: f64) -> Option<PlaceId> {
        let street = |s: &&Stop| s.street;
        let (behind, ahead) = self.stops.split_at(self.reached(done));
        let on = behind
            .iter()
            .rfind(street)
            .or_else(|| ahead.iter().find(street));
        on.map(|s| s.place)
    }

    /// Between which two cells of the plan he is when so much of the way is done, and how much of what lies between them he
    /// has done. None = he walks where the plan has no ground.
    #[allow(clippy::type_complexity)]
    pub fn leg(&self, done: f64) -> Option<((i32, i32), (i32, i32), f64)> {
        let n = self.reached(done).min(self.stops.len().checked_sub(1)?);
        let (a, b) = (self.stops.get(n.checked_sub(1)?)?, self.stops.get(n)?);
        let m = done * self.stops.last()?.m - a.m;
        let part = if b.m > a.m { m / (b.m - a.m) } else { 1.0 };
        Some((a.cell?, b.cell?, part.clamp(0.0, 1.0)))
    }
}

/// Takes the place graphs into use for those who walk.
pub fn take(st: &mut WorldState, roads: Arc<GraphRoads>) {
    Arc::make_mut(&mut st.villages).walks = Arc::new(Walks {
        roads,
        known: Mutex::default(),
    });
}

/// The road between two places of a settlement; None = there is no graph, or no way in it.
fn road(st: &WorldState, site: SiteId, from: PlaceId, to: PlaceId) -> Option<Arc<WalkRoad>> {
    let walks = &st.villages.walks;
    let mut known = walks.known.lock().unwrap_or_else(PoisonError::into_inner);
    let found = known.entry((site, from, to)).or_insert_with(|| {
        let (g, opts) = (walks.roads.place_graph(site)?, &walks.roads.opts);
        let r = route(g, from, to, opts);
        let mut m = 0.0;
        let ways = r.links.iter().map(|i| opts.weight(&g.links[*i]));
        let far = std::iter::once(0.0).chain(ways.map(|w| {
            m += w;
            m
        }));
        let stop = |(id, m): (&PlaceId, f64)| {
            let p = g.place(*id).ok()?;
            Some(Stop {
                place: *id,
                street: p.kind == PlaceKind::Street,
                cell: p.cell,
                m,
            })
        };
        let stops: Option<Vec<Stop>> = r.places.iter().zip(far).map(stop).collect();
        Some(Arc::new(WalkRoad {
            stops: stops.filter(|s| !s.is_empty())?,
            metres: r.metres.filter(|_| r.unknown == 0),
        }))
    });
    found.clone()
}

/// The stretch of street somebody is on who walks between two places of his settlement at `at`. None = nobody knows his road.
pub(crate) fn stretch_on(
    st: &WorldState,
    site: SiteId,
    who: PersonId,
    at: Instant,
) -> Option<PlaceId> {
    let w = st.whereabouts.walk_at(ActorId::Person(who), at)?;
    road(st, site, w.frm, w.to)?.stretch(w.progress(at))
}

/// The walk somebody is on between two places of his settlement at `at`, and the road he takes, where it is known.
pub fn walk_of(
    st: &WorldState,
    who: PersonId,
    at: Instant,
) -> Option<(we_contracts::space::Transit, Option<Arc<WalkRoad>>)> {
    let site = st.people.get(who).filter(|p| !p.on_road())?.core.site;
    let w = st.whereabouts.walk_at(ActorId::Person(who), at)?;
    let road = road(st, site, w.frm, w.to);
    Some((w, road))
}
