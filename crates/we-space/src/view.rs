//! Place perception filter (s09 3.15): what an observer may know about the place he is in, given his
//! percepts. Engine API returning enums only (no prose, no engine ids of people). Also the spot of a point,
//! who is beside and in front, and the phase of the day.

use crate::arena::{angle_diff, bearing_xy, dist_xy, ArenaView};
use crate::consts::anthro::{body_radius_m, ADULT_HEIGHT_M};
use crate::consts::{EPS, STEP_M};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::arena::Arena;
use we_contracts::keys::{PropKey, SpecKey, SpeciesId};
use we_contracts::perception::{Percept, PerceptSource};
use we_contracts::scales::PerceptLevel;
use we_contracts::scales::{ArenaPosture, BearingKey, Channel, DistBand, DoorKind, DoorState, Light, LinkKind, PlaceKind, SightLevel};
use we_contracts::space::{Place, PlaceGraph};
use we_core::geo::Xy;
use we_core::id::{ActorId, ItemId, PlaceId};

/// Far social distance, m (12 ft, Hall 1966 *The Hidden Dimension*).
pub const HALL_SOCIAL_M: f64 = 3.66;
/// Personal distance, m (4 ft).
pub const HALL_PERSONAL_M: f64 = 1.22;
/// Arm reach (fist), m.
pub const ARM_REACH_M: f64 = 0.7;

/// Touch distance: 0.7 + body radius = 0.921445 m.
pub fn touch_m() -> f64 {
    ARM_REACH_M + body_radius_m(ADULT_HEIGHT_M)
}

/// near_m(h) = 0.7 + radius + 0.415 h (1.631 m at 1.71); used for "beside" checks \[s09 7.6\].
pub fn near_m(h: f64) -> f64 {
    ARM_REACH_M + body_radius_m(h) + 0.415 * h
}

/// Distance band (upper bounds inclusive): close <= 0.921, two steps <= 1.419, few steps <= 3.66, ten steps
/// <= 7.0965, twenty steps <= 14.193, else far.
pub fn dist_band(d: f64) -> DistBand {
    if d <= touch_m() {
        DistBand::Close
    } else if d <= 2.0 * STEP_M {
        DistBand::TwoSteps
    } else if d <= HALL_SOCIAL_M {
        DistBand::FewSteps
    } else if d <= 10.0 * STEP_M {
        DistBand::TenSteps
    } else if d <= 20.0 * STEP_M {
        DistBand::TwentySteps
    } else {
        DistBand::Far
    }
}

/// How a perceived source is identified (never by an engine id of a person).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Identity {
    /// A name the observer knows (an opaque name key of the knowledge layer).
    Known(PropKey),
    /// A description from signs ("old_man", "soldier").
    Description(Vec<PropKey>),
    Species(SpeciesId),
    Unknown,
}

/// One percept entry handed to the filter by perception.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeenEntry {
    pub src: Option<PerceptSource>,
    pub channel: Channel,
    pub sight: Option<SightLevel>,
    pub dist_m: Option<f64>,
    pub place: Option<PlaceId>,
    pub posture: Option<ArenaPosture>,
    pub identity: Option<Identity>,
    pub activity: Option<PropKey>,
    pub signs: Vec<PropKey>,
    pub bearing: Option<BearingKey>,
}

impl SeenEntry {
    /// Build a filter entry from a percept: distance and place are the percept's own (s09 3.15). Identity,
    /// posture and activity are left to the knowledge layer (None); the percept's trait values become signs,
    /// sorted and deduplicated.
    pub fn from_percept(p: &Percept) -> SeenEntry {
        let sight = match p.level {
            PerceptLevel::Sight(s) => Some(s),
            _ => None,
        };
        let mut signs: Vec<PropKey> = p.traits.iter().map(|(_, v)| v.clone()).collect();
        signs.sort();
        signs.dedup();
        SeenEntry {
            src: Some(p.src),
            channel: p.channel(),
            sight,
            dist_m: p.dist_m.filter(|d| d.is_finite() && *d >= 0.0),
            place: p.place,
            posture: None,
            identity: None,
            activity: None,
            signs,
            bearing: Some(p.bearing),
        }
    }
}

/// place_view over contracts percepts.
pub fn place_view_percepts(place: &Place, percepts: &[Percept], cx: &ViewCtx) -> PlaceView {
    let entries: Vec<SeenEntry> = percepts.iter().map(SeenEntry::from_percept).collect();
    place_view(place, &entries, cx)
}

/// Through which channel an entry is known.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    Sight,
    Hearing,
    Other,
}

/// One entry of the view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewEntry {
    pub identity: Identity,
    pub posture: Option<ArenaPosture>,
    pub activity: Option<PropKey>,
    pub signs: Vec<PropKey>,
    pub bearing: Option<BearingKey>,
    pub via: Via,
    pub touch: bool,
    pub band: Option<DistBand>,
}

/// Light through the windows.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Daylight {
    Day,
    Dusk,
    Dark,
    Unknown,
}

/// A door as seen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoorView {
    pub kind: DoorKind,
    /// Kind of the place behind.
    pub to: Option<PlaceKind>,
    /// Only when it can be seen or touched.
    pub state: Option<DoorState>,
}

/// What an observer may know of his place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceView {
    pub kind: PlaceKind,
    pub near: Vec<ViewEntry>,
    pub far: Vec<ViewEntry>,
    pub outside: Vec<ViewEntry>,
    pub window: Option<Daylight>,
    pub doors: Vec<DoorView>,
    pub things: Vec<(ItemId, SpecKey)>,
    pub can_see: bool,
}

/// Inputs of the filter besides the percepts.
pub struct ViewCtx<'a> {
    pub graph: &'a PlaceGraph,
    pub arena: Option<&'a Arena>,
    pub observer: ActorId,
    /// Items present at the place, with their typed description.
    pub items_here: &'a [(ItemId, SpecKey)],
    /// Items the percepts say are noticed.
    pub things_seen: &'a [ItemId],
    pub daylight: Daylight,
    /// A lamp or fire lights the place.
    pub lit: bool,
}

fn merge(entries: &[SeenEntry]) -> Vec<(SeenEntry, bool)> {
    let mut keyed: BTreeMap<PerceptSource, Vec<&SeenEntry>> = BTreeMap::new();
    let mut loose = Vec::new();
    for e in entries {
        match e.src {
            Some(s) => keyed.entry(s).or_default().push(e),
            None => loose.push((e.clone(), e.channel == Channel::Touch)),
        }
    }
    let mut out = Vec::new();
    for (_, list) in keyed {
        let primary = list.iter().find(|e| e.channel == Channel::Sight).copied().unwrap_or(list[0]);
        let mut m = primary.clone();
        for o in &list {
            m.sight = m.sight.or(o.sight);
            m.dist_m = m.dist_m.or(o.dist_m);
            m.place = m.place.or(o.place);
            m.posture = m.posture.or(o.posture);
            if m.identity.is_none() {
                m.identity = o.identity.clone();
            }
            if m.activity.is_none() {
                m.activity = o.activity.clone();
            }
            if m.signs.is_empty() {
                m.signs = o.signs.clone();
            }
            m.bearing = m.bearing.or(o.bearing);
        }
        let touch = list.iter().any(|e| e.channel == Channel::Touch);
        out.push((m, touch));
    }
    out.extend(loose);
    out
}

/// place_view (s09 3.15).
pub fn place_view(place: &Place, percepts: &[SeenEntry], cx: &ViewCtx) -> PlaceView {
    let av = cx.arena.map(ArenaView::new);
    let me_xy = av.as_ref().and_then(|v| v.pos(cx.observer)).map(|p| p.xy());
    let actor_of = |s: &Option<PerceptSource>| match s {
        Some(PerceptSource::Actor(a)) => Some(*a),
        _ => None,
    };
    let arena_dist = |e: &SeenEntry| -> Option<f64> {
        let a = actor_of(&e.src)?;
        let v = av.as_ref()?;
        Some(dist_xy(me_xy?, v.pos(a)?.xy()))
    };
    let mut merged = merge(percepts);
    merged.retain(|(e, _)| actor_of(&e.src) != Some(cx.observer));
    merged.sort_by(|(a, _), (b, _)| {
        let da = arena_dist(a).or(a.dist_m).unwrap_or(f64::INFINITY);
        let db = arena_dist(b).or(b.dist_m).unwrap_or(f64::INFINITY);
        da.total_cmp(&db).then(a.src.cmp(&b.src))
    });
    let mut view = PlaceView { kind: place.kind, near: vec![], far: vec![], outside: vec![], window: None, doors: vec![], things: vec![], can_see: false };
    for (e, touch) in merged {
        let target = actor_of(&e.src);
        let arena_pos = target.and_then(|t| av.as_ref().and_then(|v| v.pos(t)));
        let target_place = target.and_then(|t| av.as_ref().and_then(|v| v.place_of(t)));
        let seen_well = e.channel == Channel::Sight && e.sight.is_some_and(|s| s >= SightLevel::Silhouette);
        let posture = e.posture.or_else(|| if seen_well { arena_pos.map(|p| p.posture) } else { None });
        let via = match e.channel {
            Channel::Sight => Via::Sight,
            Channel::Hearing => Via::Hearing,
            _ => Via::Other,
        };
        let mut ve = ViewEntry { identity: e.identity.clone().unwrap_or(Identity::Unknown), posture, activity: e.activity.clone(), signs: e.signs.clone(), bearing: e.bearing, via, touch, band: None };
        let elsewhere = e.place.is_some_and(|p| p != place.id) || target_place.is_some_and(|p| p != place.id);
        if elsewhere {
            view.outside.push(ve);
            continue;
        }
        let ad = arena_dist(&e);
        ve.band = ad.or(e.dist_m).map(dist_band);
        let near = ad.is_some_and(|d| d <= HALL_SOCIAL_M) || e.dist_m.is_some_and(|d| d <= HALL_SOCIAL_M);
        if near {
            view.near.push(ve);
        } else {
            view.far.push(ve);
        }
    }
    if place.light == Light::Window && cx.daylight != Daylight::Unknown {
        view.window = Some(cx.daylight);
    }
    view.can_see = cx.lit || place.light == Light::Outdoor && cx.daylight != Daylight::Dark || matches!(cx.daylight, Daylight::Unknown | Daylight::Day | Daylight::Dusk);
    for l in cx.graph.links.iter().filter(|l| l.a == place.id || l.b == place.id) {
        let Some(d) = l.door_id.and_then(|d| cx.graph.doors.iter().find(|x| x.id == d)) else { continue };
        let other = l.other(place.id);
        let to = other.and_then(|o| cx.graph.places.iter().find(|p| p.id == o)).map(|p| p.kind);
        let at_door = match (cx.arena, me_xy) {
            (Some(a), Some(me)) => a.exits.iter().filter(|x| x.to_place == other && (x.kind == l.kind || l.kind != LinkKind::Window)).any(|x| dist_xy(me, Xy::new(x.x, x.y)) <= touch_m()),
            _ => false,
        };
        view.doors.push(DoorView { kind: d.kind, to, state: (view.can_see || at_door).then_some(if d.state == DoorState::Open { DoorState::Open } else { DoorState::Closed }) });
    }
    view.things = cx.items_here.iter().filter(|(i, _)| cx.things_seen.contains(i)).cloned().collect();
    view
}

/// Spot of a point in the arena.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spot {
    AtDoor,
    AtExit,
    Corner,
    AtWall,
    AtObstacle,
    Centre,
    Aside,
}

/// spot(xy): touch of an exit -> at door / at exit; touch of two walls -> corner; one wall -> at wall; touch
/// of an obstacle -> at obstacle; in the middle quarter box -> centre; else aside.
pub fn spot_of(a: &Arena, p: Xy) -> Spot {
    let t = touch_m();
    if let Some(x) = a.exits.iter().find(|x| dist_xy(p, Xy::new(x.x, x.y)) <= t) {
        return if x.kind == LinkKind::Door { Spot::AtDoor } else { Spot::AtExit };
    }
    let b = &a.bounds;
    let walls = [p.x - b.x0, b.x1 - p.x, p.y - b.y0, b.y1 - p.y].iter().filter(|d| **d <= t).count();
    if walls >= 2 {
        return Spot::Corner;
    }
    if walls == 1 {
        return Spot::AtWall;
    }
    if a.obstacles.iter().any(|o| {
        let dx = (o.x0 - p.x).max(0.0).max(p.x - o.x1);
        let dy = (o.y0 - p.y).max(0.0).max(p.y - o.y1);
        (dx * dx + dy * dy).sqrt() <= t
    }) {
        return Spot::AtObstacle;
    }
    let (cx, cy) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    if (p.x - cx).abs() <= b.width() / 4.0 && (p.y - cy).abs() <= b.height() / 4.0 {
        return Spot::Centre;
    }
    Spot::Aside
}

/// Others within 1.22 m of an actor, sorted by (distance, id).
pub fn beside(a: &Arena, id: ActorId) -> Vec<ActorId> {
    crate::arena::within(a, id, HALL_PERSONAL_M).into_iter().map(|x| x.0).collect()
}

/// The other within 3.66 m most in front (|off-axis| <= 60 deg), by (|angle|, distance, id).
pub fn facing_other(a: &Arena, id: ActorId) -> Option<ActorId> {
    let v = ArenaView::new(a);
    let me = v.pos(id)?;
    crate::arena::within(a, id, HALL_SOCIAL_M)
        .into_iter()
        .filter_map(|(o, d)| {
            let q = v.pos(o)?;
            let off = if d <= EPS { 0.0 } else { angle_diff(me.facing.deg(), bearing_xy(me.xy(), q.xy())).abs() };
            (off <= crate::consts::FRONT_HALF_DEG).then_some((off, d, o))
        })
        .min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.total_cmp(&y.1)).then(x.2.cmp(&y.2)))
        .map(|x| x.2)
}

/// Phase of the day.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayPhase {
    Night,
    Dawn,
    Morning,
    Day,
    Evening,
    Dusk,
}

/// phase = hour / day_h mod 1: < 0.2 night, < 0.3 dawn, < 0.4 morning, < 0.6 day, < 0.7 evening, < 0.8
/// dusk, else night.
pub fn day_phase(hour: f64, day_h: f64) -> DayPhase {
    let ph = if day_h > 0.0 { (hour / day_h).rem_euclid(1.0) } else { 0.0 };
    if ph < 0.2 {
        DayPhase::Night
    } else if ph < 0.3 {
        DayPhase::Dawn
    } else if ph < 0.4 {
        DayPhase::Morning
    } else if ph < 0.6 {
        DayPhase::Day
    } else if ph < 0.7 {
        DayPhase::Evening
    } else if ph < 0.8 {
        DayPhase::Dusk
    } else {
        DayPhase::Night
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::tests::{arena, p};
    use crate::graph::tests_support::{plain, two_link_graph};
    use we_contracts::arena::{Exit, Pos};
    use we_contracts::keys::ExitId;

    #[test]
    fn bands() {
        assert_eq!(dist_band(0.92), DistBand::Close);
        assert_eq!(dist_band(1.4), DistBand::TwoSteps);
        assert_eq!(dist_band(3.66), DistBand::FewSteps);
        assert_eq!(dist_band(7.0), DistBand::TenSteps);
        assert_eq!(dist_band(14.0), DistBand::TwentySteps);
        assert_eq!(dist_band(15.0), DistBand::Far);
        assert!((near_m(1.71) - 1.631).abs() < 1e-3);
        assert_eq!(day_phase(12.0, 24.0), DayPhase::Day);
        assert_eq!(day_phase(2.0, 24.0), DayPhase::Night);
        assert_eq!(day_phase(18.0, 24.0), DayPhase::Dusk);
    }

    #[test]
    fn view_filter() {
        let (g, _, c, _) = two_link_graph();
        let room = g.places.iter().find(|x| x.id == c).unwrap().clone();
        let mut a = arena(vec![(p(1), Pos::at(1.0, 1.0)), (p(2), Pos::at(2.0, 1.0)), (p(3), Pos::at(10.0, 10.0))]);
        a.place = c;
        a.exits.push(Exit { id: ExitId(1), x: 1.0, y: 0.5, to_place: Some(PlaceId(2)), open: false, kind: LinkKind::Door });
        let e = |id: u64, ch: Channel| SeenEntry { src: Some(PerceptSource::Actor(p(id))), channel: ch, sight: Some(SightLevel::Figure), dist_m: None, place: None, posture: None, identity: None, activity: None, signs: vec![], bearing: None };
        let ps = vec![e(2, Channel::Hearing), e(2, Channel::Sight), e(3, Channel::Sight), e(1, Channel::Sight), SeenEntry { place: Some(PlaceId(99)), ..e(4, Channel::Hearing) }];
        let items = [(ItemId(5), SpecKey::new("knife").unwrap()), (ItemId(6), SpecKey::new("cup").unwrap())];
        let cx = ViewCtx { graph: &g, arena: Some(&a), observer: p(1), items_here: &items, things_seen: &[ItemId(5)], daylight: Daylight::Dark, lit: false };
        let v = place_view(&room, &ps, &cx);
        assert_eq!(v.near.len(), 1, "merged, observer skipped");
        assert_eq!(v.near[0].via, Via::Sight);
        assert_eq!(v.near[0].posture, Some(ArenaPosture::Stand));
        assert_eq!(v.far.len(), 1);
        assert_eq!(v.outside.len(), 1);
        assert_eq!(v.window, Some(Daylight::Dark));
        assert!(!v.can_see);
        assert_eq!(v.doors.len(), 1);
        assert!(v.doors[0].state.is_some(), "observer touches the door");
        assert_eq!(v.things.len(), 1);
        assert_eq!(spot_of(&a, Xy::new(1.0, 0.6)), Spot::AtDoor);
        assert_eq!(spot_of(&a, Xy::new(0.2, 19.8)), Spot::Corner);
        assert_eq!(spot_of(&a, Xy::new(10.0, 10.0)), Spot::Centre);
        assert_eq!(beside(&a, p(1)), vec![p(2)]);
        let mut b = arena(vec![(p(1), Pos::at(1.0, 1.0)), (p(2), Pos::at(1.0, 3.0)), (p(3), Pos::at(3.0, 1.0))]);
        b.place = PlaceId(1);
        assert_eq!(facing_other(&b, p(1)), Some(p(2)));
        let _ = plain(1, PlaceKind::Room, None);
    }

    #[test]
    fn from_percepts() {
        use we_contracts::scales::{HearLevel, PerceptLevel};
        let (g, _, c, _) = two_link_graph();
        let room = g.places.iter().find(|x| x.id == c).unwrap().clone();
        let mut a = arena(vec![(p(1), Pos::at(1.0, 1.0)), (p(2), Pos::at(2.0, 1.0))]);
        a.place = c;
        let mk = |id: u64, level: PerceptLevel| Percept { src: PerceptSource::Actor(p(id)), level, bearing: BearingKey::Ahead, what: vec![], traits: vec![], flags: vec![], strength: 1.0, dist_m: None, place: None };
        let seen = mk(2, PerceptLevel::Sight(SightLevel::Figure));
        let heard = mk(2, PerceptLevel::Hearing(HearLevel::Voice));
        let e = SeenEntry::from_percept(&Percept { dist_m: Some(f64::NAN), ..seen.clone() });
        assert_eq!(e.sight, Some(SightLevel::Figure));
        assert_eq!(e.channel, Channel::Sight);
        assert_eq!(e.dist_m, None, "a non-finite distance is a gap");
        assert_eq!(SeenEntry::from_percept(&heard).sight, None);
        let cx = ViewCtx { graph: &g, arena: Some(&a), observer: p(1), items_here: &[], things_seen: &[], daylight: Daylight::Day, lit: true };
        let pv = place_view_percepts(&room, &[heard.clone(), seen.clone()], &cx);
        let direct = place_view(&room, &[SeenEntry::from_percept(&heard), SeenEntry::from_percept(&seen)], &cx);
        assert_eq!(pv, direct);
        assert_eq!(pv.near.len(), 1);
        assert_eq!(pv.near[0].via, Via::Sight);
        assert_eq!(pv.near[0].bearing, Some(BearingKey::Ahead));
    }

    /// REQ-SPACE-4: without an arena the distance and the place of a percept are its own, and they decide
    /// between near, far and outside. A percept without them stays unknown: in the far list, last, no band.
    #[test]
    fn a_percept_carries_its_distance_and_place() {
        let (g, _, c, _) = two_link_graph();
        let room = g.places.iter().find(|x| x.id == c).unwrap().clone();
        let mk = |id: u64, dist_m: f64, place: PlaceId| Percept { src: PerceptSource::Actor(p(id)), level: PerceptLevel::Sight(SightLevel::Figure), bearing: BearingKey::Ahead, what: vec![], traits: vec![], flags: vec![], strength: 1.0, dist_m: Some(dist_m), place: Some(place) };
        let unknown = Percept { dist_m: None, place: None, ..mk(5, 1.4, c) };
        let e = SeenEntry::from_percept(&unknown);
        assert_eq!((e.dist_m, e.place), (None, None));
        let e = SeenEntry::from_percept(&mk(2, 1.4, c));
        assert_eq!((e.dist_m, e.place), (Some(1.4), Some(c)));
        let seen = [unknown, mk(2, 1.4, c), mk(3, 7.0, c), mk(4, 1.4, PlaceId(2))];
        let cx = ViewCtx { graph: &g, arena: None, observer: p(1), items_here: &[], things_seen: &[], daylight: Daylight::Day, lit: true };
        let v = place_view_percepts(&room, &seen, &cx);
        assert_eq!((v.near.len(), v.far.len(), v.outside.len()), (1, 2, 1));
        assert_eq!((v.near[0].band, v.far[0].band), (Some(DistBand::TwoSteps), Some(DistBand::TenSteps)));
        assert_eq!(v.far[1].band, None, "an unknown distance gets no band");
        assert_eq!(v.outside[0].band, None);
    }
}
