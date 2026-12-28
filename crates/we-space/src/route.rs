//! Routing and travel time (s09 3.5): routes in the place graph with a defined tie-break, travel minutes from
//! an injected speed function plus door handling, road trips between settlements with sleep and halts, the
//! cost of leaving, scene length hints, the "go to" menu, and congestion \[NEW\].

use crate::crowd::{flow_speed, WEIDMANN_V0};
use crate::doors::{door_seconds, DoorActor, DoorVerb};
use crate::error::{SpaceError, SpaceResult};
use crate::graph::{path, PathOpts};
use crate::transport::{mode_speed_ms, TransportMode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::config::SpaceConfig;
use we_contracts::keys::DoorId;
use we_contracts::scales::{DoorState, LinkKind, PlaceKind, PlaceMedium};
use we_contracts::space::{Place, PlaceGraph};
use we_contracts::world::Trip as ContractTrip;
use we_core::gap::Gap;
use we_core::id::{PlaceId, SiteId};

/// A route through the place graph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub ok: bool,
    pub places: Vec<PlaceId>,
    /// Link indices into the graph's links, in travel order.
    pub links: Vec<usize>,
    /// Sum of the known lengths, m (None when there is no route).
    pub metres: Option<f64>,
    /// Links of unknown length.
    pub unknown: u32,
    /// \[NEW\] Upper estimate with every unknown length estimated (s09 7.1).
    pub metres_hi: Option<f64>,
    /// Doors on the way that are not open.
    pub doors: Vec<DoorId>,
}

/// route(graph, a, b): a == b -> ok with 0 m; no path -> ok = false.
pub fn route(g: &PlaceGraph, a: PlaceId, b: PlaceId, opts: &PathOpts) -> Route {
    let Some(links) = path(g, a, b, opts) else {
        return Route { ok: false, places: vec![], links: vec![], metres: None, unknown: 0, metres_hi: None, doors: vec![] };
    };
    let mut places = vec![a];
    let mut cur = a;
    let mut metres = 0.0;
    let mut hi = 0.0;
    let mut unknown = 0;
    let mut doors = Vec::new();
    for &i in &links {
        let l = &g.links[i];
        cur = l.other(cur).unwrap_or(cur);
        places.push(cur);
        match l.length_m {
            Some(x) => {
                metres += x;
                hi += x;
            }
            None => {
                unknown += 1;
                hi += opts.weight(l);
            }
        }
        if let Some(d) = l.door_id {
            if g.doors.iter().find(|x| x.id == d).is_some_and(|x| x.state != DoorState::Open) {
                doors.push(d);
            }
        }
    }
    Route { ok: true, places, links, metres: Some(metres), unknown, metres_hi: Some(hi), doors }
}

/// Speed on a link, m/s: (link kind, medium, destination place). Stairs links carry vertical metres, so the
/// function is expected to give a vertical speed for them. None or <= 0 = cannot move.
pub trait SpeedFn {
    fn speed_ms(&self, kind: LinkKind, medium: PlaceMedium, to: &Place) -> Option<f64>;
}

impl<F: Fn(LinkKind, PlaceMedium, &Place) -> Option<f64>> SpeedFn for F {
    fn speed_ms(&self, kind: LinkKind, medium: PlaceMedium, to: &Place) -> Option<f64> {
        self(kind, medium, to)
    }
}

/// Travel time of a route.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TravelTime {
    /// Minutes with unknown lengths counted 0 (>= 1 when the route has a link).
    pub minutes: f64,
    /// \[NEW\] Minutes with unknown lengths estimated.
    pub minutes_hi: f64,
    pub door_s: f64,
    pub gaps: Vec<Gap>,
}

/// \[NEW\] Floor of the congestion factor: a jammed place is slow, never impassable.
pub const CONGESTION_MIN: f64 = 0.05;

/// Congestion factor of a place (s09 8: speed is scaled only when occupants exceed capacity). At or below
/// capacity (or with no capacity / area data) 1.0; above it, \[NEW\] the Weidmann speed at density
/// occupants/area relative to the Weidmann speed at the capacity density, so the factor is continuous at
/// capacity, clamped to [CONGESTION_MIN, 1].
pub fn congestion_factor(place: &Place, occupants: u32) -> f64 {
    let (Some(a), Some(cap)) = (place.area_m2, place.capacity) else { return 1.0 };
    if !(a > 0.0) || occupants <= cap {
        return 1.0;
    }
    let v_cap = flow_speed(f64::from(cap) / a, WEIDMANN_V0);
    if !(v_cap > 0.0) {
        return CONGESTION_MIN;
    }
    (flow_speed(f64::from(occupants) / a, WEIDMANN_V0) / v_cap).clamp(CONGESTION_MIN, 1.0)
}

/// Minutes of a route (s09 3.5 minutes_detail). Door handling: locked -> unlock (by key from outside) + open;
/// closed -> open. No body -> no door time and a gap. 'occupants' scales speed by congestion \[NEW\].
pub fn route_minutes(g: &PlaceGraph, r: &Route, speed: &dyn SpeedFn, actor: Option<&DoorActor>, occupants: Option<&BTreeMap<PlaceId, u32>>, opts: &PathOpts) -> SpaceResult<TravelTime> {
    let mut lo = 0.0;
    let mut hi = 0.0;
    let mut gaps = Vec::new();
    for (k, &i) in r.links.iter().enumerate() {
        let l = &g.links[i];
        let to_id = r.places.get(k + 1).copied().unwrap_or(l.b);
        let to = g.places.iter().find(|p| p.id == to_id).ok_or_else(|| SpaceError::UnknownPlace(to_id.to_string()))?;
        let (m, known) = match l.length_m {
            Some(x) => (x, true),
            None => (opts.weight(l), false),
        };
        let medium = if l.kind == LinkKind::Water { PlaceMedium::Water } else { to.medium };
        let mut v = speed.speed_ms(l.kind, medium, to).unwrap_or(0.0);
        if let Some(occ) = occupants {
            v *= congestion_factor(to, occ.get(&to_id).copied().unwrap_or(0));
        }
        if !(v > 0.0) || !v.is_finite() {
            return Err(SpaceError::CannotMove(v));
        }
        // A threshold of 0 m takes no time, but only who can move gets over it (asked above).
        if m <= 0.0 {
            continue;
        }
        let t = m / v / 60.0;
        if known {
            lo += t;
        }
        hi += t;
    }
    let mut door_s = 0.0;
    if !r.doors.is_empty() {
        match actor {
            None => gaps.push(Gap::new("space.travel.body_view")),
            Some(a) => {
                for d in &r.doors {
                    let Some(door) = g.doors.iter().find(|x| x.id == *d) else { continue };
                    let mut parts = vec![door_seconds(DoorVerb::Open, a.fine_hands, false)];
                    if door.state == DoorState::Locked {
                        parts.push(door_seconds(DoorVerb::Unlock, a.fine_hands, !a.inside && a.has_key(*d)));
                    }
                    for p in parts {
                        match p.into_result() {
                            Ok(s) if s.is_finite() => door_s += s,
                            Ok(_) => return Err(SpaceError::CannotMove(0.0)),
                            Err(gp) => gaps.push(gp),
                        }
                    }
                }
            }
        }
    }
    let mut minutes = lo + door_s / 60.0;
    let mut minutes_hi = hi + door_s / 60.0;
    if !r.links.is_empty() {
        minutes = minutes.max(1.0);
        minutes_hi = minutes_hi.max(1.0);
    }
    Ok(TravelTime { minutes, minutes_hi, door_s, gaps })
}

// ---------------------------------------------------------------- roads between settlements

/// Kind of a road between settlements.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoadKind {
    Road,
    Track,
    River,
    SeaLane,
    Current,
    Mixed,
}

/// A road of the society geography.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Road {
    pub a: SiteId,
    pub b: SiteId,
    pub km: f64,
    pub kind: RoadKind,
}

/// A road route.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoadRoute {
    pub sites: Vec<SiteId>,
    pub km: f64,
}

fn road_ok(kind: RoadKind, mode: TransportMode) -> bool {
    if mode.water() {
        matches!(kind, RoadKind::SeaLane | RoadKind::Current | RoadKind::Mixed)
    } else {
        !matches!(kind, RoadKind::SeaLane | RoadKind::Current)
    }
}

/// Shortest road route by km (water modes: sea lanes, currents, mixed; land modes: no sea lanes or
/// currents; parallel roads keep the shorter). Ties: km, hops, site sequence.
pub fn road_route(roads: &[Road], a: SiteId, b: SiteId, mode: TransportMode) -> Option<RoadRoute> {
    if a == b {
        return Some(RoadRoute { sites: vec![a], km: 0.0 });
    }
    let mut adj: BTreeMap<SiteId, BTreeMap<SiteId, f64>> = BTreeMap::new();
    for r in roads.iter().filter(|r| road_ok(r.kind, mode) && r.km.is_finite() && r.km >= 0.0 && r.a != r.b) {
        for (x, y) in [(r.a, r.b), (r.b, r.a)] {
            let e = adj.entry(x).or_default();
            match e.get(&y) {
                Some(old) if !(r.km < *old) => {}
                _ => {
                    e.insert(y, r.km);
                }
            }
        }
    }
    type L = (f64, usize, Vec<SiteId>);
    let better = |x: &L, y: &L| match x.0.total_cmp(&y.0) {
        core::cmp::Ordering::Less => true,
        core::cmp::Ordering::Greater => false,
        core::cmp::Ordering::Equal => (x.1, &x.2) < (y.1, &y.2),
    };
    let mut best: BTreeMap<SiteId, L> = BTreeMap::new();
    best.insert(a, (0.0, 0, vec![a]));
    let mut done = BTreeSet::new();
    loop {
        let mut cur: Option<(SiteId, L)> = None;
        for (s, l) in &best {
            if !done.contains(s) && cur.as_ref().is_none_or(|(_, c)| better(l, c)) {
                cur = Some((*s, l.clone()));
            }
        }
        let (s, lab) = cur?;
        if s == b {
            return Some(RoadRoute { sites: lab.2, km: lab.0 });
        }
        done.insert(s);
        if let Some(ns) = adj.get(&s) {
            for (t, km) in ns {
                if done.contains(t) {
                    continue;
                }
                let mut seq = lab.2.clone();
                seq.push(*t);
                let cand = (lab.0 + km, lab.1 + 1, seq);
                if best.get(t).is_none_or(|o| better(&cand, o)) {
                    best.insert(*t, cand);
                }
            }
        }
    }
}

/// Normal wake time per 24 h, min (Borbely 1982 two-process sleep). These three are human references: only their
/// shares are used, of a day of any length.
pub const NORM_WAKE_MIN: f64 = 960.0;
pub const NORM_SLEEP_MIN: f64 = 480.0;
/// A march day of walking, min (FM 21-18: 8 h, 32 km at 4 km/h [S]).
pub const MARCH_DAY_MIN: f64 = 480.0;

/// Share of the day spent moving: carried modes 1; otherwise awake - halt = 2/3 - 2/3 (1 - 480/960) = 1/3.
pub fn travel_share(mode: TransportMode) -> f64 {
    if mode.carried() {
        return 1.0;
    }
    let awake = NORM_WAKE_MIN / (NORM_SLEEP_MIN + NORM_WAKE_MIN);
    let halt = awake * (1.0 - MARCH_DAY_MIN / NORM_WAKE_MIN);
    awake - halt
}

/// Python math.isclose with the default relative tolerance 1e-9 (s09 7.11).
pub fn isclose(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
}

/// A trip between settlements.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TripPlan {
    pub route: RoadRoute,
    pub mode: TransportMode,
    pub speed_ms: f64,
    pub share: f64,
    /// World minutes from departure to arrival (>= 1).
    pub minutes: f64,
    /// 0 for a same-day trip, else nights + 1.
    pub days: u32,
}

impl TripPlan {
    pub fn contract(&self) -> ContractTrip {
        ContractTrip { km: self.route.km, minutes: self.minutes.ceil().max(0.0) as u32, mode: self.mode.travel() }
    }
}

/// Split moving minutes into days of travel (s09 3.5): returns (minutes, days).
pub fn split_days(moving: f64, per_day: f64, day_min: f64) -> (f64, u32) {
    if moving <= per_day || isclose(moving, per_day) {
        return (moving.max(1.0), 0);
    }
    let ratio = moving / per_day;
    let r = we_core::math::round_half_even(ratio);
    let full = if isclose(ratio, r) { r } else { ratio.ceil() } - 1.0;
    let rest = moving - full * per_day;
    ((full * day_min + rest).max(1.0), full as u32 + 1)
}

/// trip_between: road route, speed (walk: the given body speed, else the mode speed), share of the day and
/// the day split. None (with a gap) when there is no route or no speed. 'g' and 'air_density' of the place set the
/// speed of a mode that has none of its own (`mode_speed_ms`).
#[allow(clippy::too_many_arguments)]
pub fn trip_between(roads: &[Road], a: SiteId, b: SiteId, mode: TransportMode, speed_ms: Option<f64>, day_min: u32, cfg: &SpaceConfig, g: f64, air_density: f64) -> Result<TripPlan, Gap> {
    let route = road_route(roads, a, b, mode).ok_or_else(|| Gap::new("space.trip.no_route"))?;
    let v = speed_ms.filter(|v| *v > 0.0 && v.is_finite()).or_else(|| mode_speed_ms(mode, cfg, g, air_density)).ok_or_else(|| Gap::new("space.trip.speed"))?;
    let share = travel_share(mode);
    let day = f64::from(day_min.max(1));
    let per_day = share * day;
    let moving = route.km * 1000.0 / v / 60.0;
    let (minutes, days) = split_days(moving, per_day, day);
    Ok(TripPlan { route, mode, speed_ms: v, share, minutes, days })
}

// ---------------------------------------------------------------- leaving, scene length, menu

/// One row of a schedule: be at 'place' at minute 'at_min'.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DueRow {
    pub at_min: i64,
    pub place: PlaceId,
}

/// The honest cost of leaving now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LeaveCost {
    pub minutes: f64,
    pub arrive: i64,
    pub due: Option<DueRow>,
    /// Minutes late at the next due row.
    pub late: i64,
}

/// leave_cost: arrive = now + ceil(minutes to target); due = earliest row with at_min >= now (ties by place);
/// extra = minutes target -> due.place (0 if same or no path); late = max(0, ceil(arrive + extra - due)).
pub fn leave_cost(g: &PlaceGraph, here: PlaceId, target: PlaceId, now: i64, schedule: &[DueRow], speed: &dyn SpeedFn, actor: Option<&DoorActor>, opts: &PathOpts) -> SpaceResult<Option<LeaveCost>> {
    let r = route(g, here, target, opts);
    if !r.ok {
        return Ok(None);
    }
    let minutes = route_minutes(g, &r, speed, actor, None, opts)?.minutes;
    let arrive = now + minutes.ceil() as i64;
    let due = schedule.iter().filter(|d| d.at_min >= now).min_by_key(|d| (d.at_min, d.place)).cloned();
    let late = match &due {
        None => 0,
        Some(d) => {
            let extra = if d.place == target {
                0.0
            } else {
                let r2 = route(g, target, d.place, opts);
                if r2.ok {
                    route_minutes(g, &r2, speed, actor, None, opts)?.minutes
                } else {
                    0.0
                }
            };
            ((arrive as f64 + extra - d.at_min as f64).ceil() as i64).max(0)
        }
    };
    Ok(Some(LeaveCost { minutes, arrive, due, late }))
}

/// scene_length_hint: limits = [next - route_min - now] if a next row, [activity_until - now]; if none and
/// busy_until > now -> [busy_until - now]; result max(0, floor(min)).
pub fn scene_length_hint(now: i64, next_at: Option<i64>, route_min: f64, activity_until: Option<i64>, busy_until: Option<i64>) -> Option<u32> {
    let mut limits: Vec<f64> = Vec::new();
    if let Some(n) = next_at {
        limits.push(n as f64 - route_min - now as f64);
    }
    if let Some(a) = activity_until {
        limits.push((a - now) as f64);
    }
    if limits.is_empty() {
        if let Some(b) = busy_until.filter(|b| *b > now) {
            limits.push((b - now) as f64);
        }
    }
    limits.into_iter().reduce(f64::min).map(|m| m.floor().max(0.0) as u32)
}

/// The "go to" menu: places the person knows, reachable from here (doors ignored), sorted by id.
pub fn known_targets(g: &PlaceGraph, known: &[PlaceId], here: PlaceId) -> Vec<(PlaceId, PlaceKind)> {
    let reach = g.reachable(here);
    let mut v: Vec<(PlaceId, PlaceKind)> = known.iter().filter(|p| **p != here && reach.contains(p)).filter_map(|p| g.places.iter().find(|x| x.id == *p).map(|x| (x.id, x.kind))).collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod congestion_tests {
    use super::*;
    use crate::graph::tests_support::plain;
    use we_contracts::scales::PlaceKind;

    #[test]
    fn congestion_only_above_capacity() {
        let p = plain(1, PlaceKind::Room, Some(26.0));
        assert_eq!(p.capacity, Some(52));
        assert_eq!(congestion_factor(&p, 0), 1.0);
        assert_eq!(congestion_factor(&p, 30), 1.0);
        assert_eq!(congestion_factor(&p, 52), 1.0);
        let f = congestion_factor(&p, 80);
        assert!((CONGESTION_MIN..1.0).contains(&f), "{f}");
        assert!(congestion_factor(&p, 100) <= f);
        // jam density: slow, never impassable
        assert_eq!(congestion_factor(&p, 1000), CONGESTION_MIN);
        let none = plain(2, PlaceKind::Room, None);
        assert_eq!(congestion_factor(&none, 1000), 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::tests_support::two_link_graph;
    use we_core::id::CellId;

    fn walk(_: LinkKind, _: PlaceMedium, _: &Place) -> Option<f64> {
        Some(1.25)
    }

    #[test]
    fn minutes() {
        let (mut g, a, c, d) = two_link_graph();
        let o = PathOpts::default();
        let r = route(&g, a, c, &o);
        assert!(r.ok && r.metres == Some(100.0) && r.links.len() == 2);
        let t = route_minutes(&g, &r, &walk, Some(&DoorActor::adult()), None, &o).unwrap();
        assert!((t.minutes - 100.0 / 1.25 / 60.0).abs() < 1e-9, "{}", t.minutes);
        assert!((t.minutes - 1.3333).abs() < 1e-3);
        crate::graph::set_door_state(&mut g, d, DoorState::Closed);
        let r = route(&g, a, c, &o);
        assert_eq!(r.doors, vec![d]);
        let t = route_minutes(&g, &r, &walk, Some(&DoorActor::adult()), None, &o).unwrap();
        assert!((t.door_s - 1.298).abs() < 1e-3);
        crate::graph::set_door_state(&mut g, d, DoorState::Locked);
        let outside = DoorActor { inside: false, keys: vec![d], ..DoorActor::adult() };
        let t = route_minutes(&g, &route(&g, a, c, &o), &walk, Some(&outside), None, &o).unwrap();
        assert!((t.door_s - (3.417 + 1.298)).abs() < 2e-3, "{}", t.door_s);
        let nobody = route_minutes(&g, &route(&g, a, c, &o), &walk, None, None, &o).unwrap();
        assert_eq!(nobody.door_s, 0.0);
        assert_eq!(nobody.gaps[0].code.as_str(), "space.travel.body_view");
        assert!(route_minutes(&g, &r, &|_: LinkKind, _: PlaceMedium, _: &Place| Some(0.0), None, None, &o).is_err());
        let mut occ = BTreeMap::new();
        occ.insert(c, 500);
        let jam = route_minutes(&g, &route(&g, a, c, &o), &walk, Some(&DoorActor::adult()), Some(&occ), &o).unwrap();
        occ.insert(c, 60);
        let slow = route_minutes(&g, &route(&g, a, c, &o), &walk, Some(&DoorActor::adult()), Some(&occ), &o).unwrap();
        assert!(slow.minutes > t.minutes - t.door_s / 60.0, "congestion slows");
        assert!(jam.minutes > slow.minutes && jam.minutes.is_finite(), "jammed: slow, not impassable");
        occ.insert(c, 40);
        let at_cap = route_minutes(&g, &route(&g, a, c, &o), &walk, Some(&DoorActor::adult()), Some(&occ), &o).unwrap();
        let free = route_minutes(&g, &route(&g, a, c, &o), &walk, Some(&DoorActor::adult()), None, &o).unwrap();
        assert!((at_cap.minutes - free.minutes).abs() < 1e-12, "no slowdown at capacity");
    }

    #[test]
    fn a_link_of_no_length_needs_a_speed_too() {
        let (mut g, a, c, _) = two_link_graph();
        for l in &mut g.links {
            l.length_m = Some(0.0);
        }
        let o = PathOpts::default();
        let r = route(&g, a, c, &o);
        assert!(r.ok && r.links.len() == 2, "{r:?}");
        assert_eq!(route_minutes(&g, &r, &walk, Some(&DoorActor::adult()), None, &o).unwrap().minutes, 1.0);
        for speed in [Some(0.0), None] {
            let lame = move |_: LinkKind, _: PlaceMedium, _: &Place| speed;
            assert!(matches!(route_minutes(&g, &r, &lame, Some(&DoorActor::adult()), None, &o), Err(SpaceError::CannotMove(_))), "{speed:?}");
        }
    }

    #[test]
    fn trips() {
        let s = |n| SiteId { cell: CellId(n), nth: 0 };
        use we_core::units::G0;
        let walk_v = 4.0 / 3.6;
        let per_day = 1440.0 / 3.0;
        let km = 2.0 * per_day * 60.0 * walk_v / 1000.0;
        let roads = vec![Road { a: s(1), b: s(2), km, kind: RoadKind::Road }, Road { a: s(1), b: s(2), km: km * 3.0, kind: RoadKind::Road }, Road { a: s(1), b: s(3), km: 5.0, kind: RoadKind::SeaLane }];
        let cfg = SpaceConfig::default();
        let t = trip_between(&roads, s(1), s(2), TransportMode::Walk, Some(walk_v), 1440, &cfg, G0, 1.2).unwrap();
        assert_eq!(t.days, 2);
        assert!((t.minutes - (1440.0 + per_day)).abs() < 1e-6, "{}", t.minutes);
        assert!((travel_share(TransportMode::Walk) - 1.0 / 3.0).abs() < 1e-12);
        assert_eq!(travel_share(TransportMode::Cart), 1.0);
        assert_eq!(split_days(per_day, per_day, 1440.0), (per_day, 0));
        assert!(trip_between(&roads, s(1), s(3), TransportMode::Walk, Some(walk_v), 1440, &cfg, G0, 1.2).is_err(), "no land road");
        assert!(trip_between(&roads, s(1), s(3), TransportMode::Boat, None, 1440, &cfg, G0, 1.2).is_ok());
        assert_eq!(road_route(&roads, s(1), s(2), TransportMode::Walk).unwrap().km, km);
    }

    #[test]
    fn leaving_and_hints() {
        let (g, a, c, _) = two_link_graph();
        let o = PathOpts::default();
        let sched = vec![DueRow { at_min: 100, place: c }];
        let lc = leave_cost(&g, a, c, 99, &sched, &walk, Some(&DoorActor::adult()), &o).unwrap().unwrap();
        assert_eq!(lc.arrive, 101);
        assert_eq!(lc.late, 1);
        assert_eq!(scene_length_hint(10, Some(60), 5.0, Some(40), None), Some(30));
        assert_eq!(scene_length_hint(10, None, 0.0, None, Some(25)), Some(15));
        assert_eq!(scene_length_hint(10, None, 0.0, None, None), None);
        let k = known_targets(&g, &[c, a, PlaceId(999)], a);
        assert_eq!(k.len(), 1);
    }
}
