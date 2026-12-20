//! Whereabouts registry (s09 3.6): the authoritative "where is everybody", with no instantaneous moves
//! (transits) and a log of placements, departures and arrivals.

use crate::error::{SpaceError, SpaceResult};
use crate::graph::PathOpts;
use crate::route::{route, route_minutes, SpeedFn};
use crate::transport::TransportMode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::space::{PlaceGraph, Transit, Whereabout};
use we_core::geo::Xy;
use we_core::id::{ActorId, PlaceId};
use we_core::time::{Instant, Span};

/// Kind of a movement event.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveEventKind {
    Placed,
    Left,
    Arrived,
}

/// A movement event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveEvent {
    pub t: Instant,
    pub person: ActorId,
    pub kind: MoveEventKind,
    pub place: PlaceId,
    pub to: Option<PlaceId>,
}

/// Why someone is not free.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotFree {
    Unknown,
    Transit { from: Instant },
    Busy { from: Instant },
    Elsewhere,
}

/// The registry.
///
/// Serialized as `{"people": [[actor, row], ...]}` (sorted pairs, so plain serde_json and canonical
/// JSON both accept it). The movement event list is a transient log for the current run (read through
/// `events` / `events_since`, bounded with `prune_before`); it is not part of a save.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct WhereaboutsRegistry {
    #[serde(with = "we_contracts::validate::pairs")]
    people: BTreeMap<ActorId, Whereabout>,
    #[serde(skip)]
    events: Vec<MoveEvent>,
}

impl WhereaboutsRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every row, in actor order.
    pub fn rows(&self) -> impl Iterator<Item = &Whereabout> + '_ {
        self.people.values()
    }

    /// A registry holding exactly these rows (journeys included); a second row of the same actor is an error.
    pub fn from_rows(rows: impl IntoIterator<Item = Whereabout>) -> SpaceResult<Self> {
        let mut r = Self::default();
        for w in rows {
            if r.people.contains_key(&w.person) {
                return Err(SpaceError::AlreadyPlaced(w.person.to_string()));
            }
            r.people.insert(w.person, w);
        }
        Ok(r)
    }

    /// Initial placement only; a person already present is an error. Event Placed when a time is given.
    pub fn place(&mut self, p: ActorId, at: PlaceId, pos: Option<Xy>, t: Option<Instant>) -> SpaceResult<()> {
        if self.people.contains_key(&p) {
            return Err(SpaceError::AlreadyPlaced(p.to_string()));
        }
        self.people.insert(p, Whereabout { person: p, place: at, pos, transit: None });
        if let Some(t) = t {
            self.events.push(MoveEvent { t, person: p, kind: MoveEventKind::Placed, place: at, to: None });
        }
        Ok(())
    }

    /// Start a journey of max(1, ceil(minutes)) whole minutes; the person is then in no place.
    pub fn start_move(&mut self, p: ActorId, to: PlaceId, now: Instant, minutes: Option<f64>, mode: TransportMode) -> SpaceResult<Transit> {
        let w = self.people.get_mut(&p).ok_or_else(|| SpaceError::UnknownPerson(p.to_string()))?;
        if w.transit.is_some() {
            return Err(SpaceError::InTransit(p.to_string()));
        }
        if w.place == to {
            return Err(SpaceError::AlreadyThere(p.to_string()));
        }
        let m = minutes.filter(|m| m.is_finite() && *m >= 0.0).ok_or_else(|| SpaceError::NoMinutes(p.to_string()))?;
        let dur = (m.ceil() as i64).max(crate::consts::MIN_STEP_MIN);
        let tr = Transit { frm: w.place, to, depart: now, arrive: now.saturating_add(Span::minutes(dur)), mode: mode.travel() };
        w.transit = Some(tr.clone());
        w.pos = None;
        self.events.push(MoveEvent { t: now, person: p, kind: MoveEventKind::Left, place: tr.frm, to: Some(to) });
        Ok(tr)
    }

    /// Route and time the move from the graph, then start it. Ok(None) when there is no route.
    pub fn move_by_graph(&mut self, g: &PlaceGraph, p: ActorId, to: PlaceId, now: Instant, speed: &dyn SpeedFn, actor: Option<&crate::doors::DoorActor>, opts: &PathOpts) -> SpaceResult<Option<Transit>> {
        let from = self.people.get(&p).ok_or_else(|| SpaceError::UnknownPerson(p.to_string()))?.place;
        let r = route(g, from, to, opts);
        if !r.ok {
            return Ok(None);
        }
        let t = route_minutes(g, &r, speed, actor, None, opts)?;
        self.start_move(p, to, now, Some(t.minutes), TransportMode::Walk).map(Some)
    }

    /// Arrivals due by 'now', sorted by (arrive, person).
    pub fn arrive_due(&self, now: Instant) -> Vec<(Instant, ActorId, PlaceId)> {
        let mut v: Vec<(Instant, ActorId, PlaceId)> = self.people.values().filter_map(|w| w.transit.as_ref().filter(|t| t.arrive <= now).map(|t| (t.arrive, w.person, t.to))).collect();
        v.sort();
        v
    }

    /// Apply due arrivals in (arrive, person) order; each Arrived event carries the arrival minute (I5).
    pub fn settle(&mut self, now: Instant) -> Vec<MoveEvent> {
        let mut out = Vec::new();
        for (t, p, to) in self.arrive_due(now) {
            if let Some(w) = self.people.get_mut(&p) {
                w.place = to;
                w.transit = None;
                let e = MoveEvent { t, person: p, kind: MoveEventKind::Arrived, place: to, to: None };
                self.events.push(e.clone());
                out.push(e);
            }
        }
        out
    }

    /// Persons at a place and not in transit, sorted (I4).
    pub fn who_at(&self, place: PlaceId) -> Vec<ActorId> {
        self.people.values().filter(|w| w.place == place && w.transit.is_none()).map(|w| w.person).collect()
    }

    pub fn where_is(&self, p: ActorId) -> Option<&Whereabout> {
        self.people.get(&p)
    }

    /// Current place (None in transit or unknown).
    pub fn place_of(&self, p: ActorId) -> Option<PlaceId> {
        self.people.get(&p).filter(|w| w.transit.is_none()).map(|w| w.place)
    }

    /// Set the arena position of a present person.
    pub fn set_pos(&mut self, p: ActorId, pos: Option<Xy>) -> bool {
        match self.people.get_mut(&p) {
            Some(w) if w.transit.is_none() => {
                w.pos = pos;
                true
            }
            _ => false,
        }
    }

    /// Is the person free at t: unknown; in transit arriving after t; busy by plan; not at (or arriving at)
    /// the given place; else free.
    pub fn free_at(&self, p: ActorId, t: Instant, busy_until: Option<Instant>, place: Option<PlaceId>) -> (bool, Option<NotFree>) {
        let Some(w) = self.people.get(&p) else { return (false, Some(NotFree::Unknown)) };
        if let Some(tr) = &w.transit {
            if tr.arrive > t {
                return (false, Some(NotFree::Transit { from: tr.arrive }));
            }
        }
        if let Some(b) = busy_until.filter(|b| *b > t) {
            return (false, Some(NotFree::Busy { from: b }));
        }
        if let Some(pl) = place {
            let there = match &w.transit {
                Some(tr) => tr.to == pl,
                None => w.place == pl,
            };
            if !there {
                return (false, Some(NotFree::Elsewhere));
            }
        }
        (true, None)
    }

    /// Events at or after t, optionally only those at a place (place or destination).
    pub fn events_since(&self, t: Instant, place: Option<PlaceId>) -> Vec<&MoveEvent> {
        self.events.iter().filter(|e| e.t >= t && place.is_none_or(|p| e.place == p || e.to == Some(p))).collect()
    }

    pub fn events(&self) -> &[MoveEvent] {
        &self.events
    }

    /// Drop events before t (bounded memory; the world ledger keeps them).
    pub fn prune_before(&mut self, t: Instant) {
        self.events.retain(|e| e.t >= t);
    }

    pub fn len(&self) -> usize {
        self.people.len()
    }
    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }
    /// Remove a person (death, leaving the world).
    pub fn remove(&mut self, p: ActorId) -> Option<Whereabout> {
        self.people.remove(&p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::PersonId;

    #[test]
    fn transit_cycle() {
        let mut r = WhereaboutsRegistry::new();
        let a = ActorId::Person(PersonId(1));
        let (x, y) = (PlaceId(1), PlaceId(2));
        r.place(a, x, None, Some(Instant::at_minute(0))).unwrap();
        assert!(r.place(a, x, None, None).is_err());
        let t = r.start_move(a, y, Instant::at_minute(10), Some(0.5), TransportMode::Walk).unwrap();
        assert_eq!(t.arrive, Instant::at_minute(11));
        assert!(r.start_move(a, y, Instant::at_minute(10), Some(0.5), TransportMode::Walk).is_err(), "double start");
        assert!(r.who_at(x).is_empty() && r.who_at(y).is_empty(), "in transit, in no place");
        assert!(r.settle(Instant::at_minute(10)).is_empty());
        let ev = r.settle(Instant::at_minute(11));
        assert_eq!(ev.len(), 1);
        assert_eq!(r.who_at(y), vec![a]);
        let kinds: Vec<MoveEventKind> = r.events().iter().map(|e| e.kind).collect();
        assert_eq!(kinds, vec![MoveEventKind::Placed, MoveEventKind::Left, MoveEventKind::Arrived]);
        assert!(r.start_move(a, y, Instant::at_minute(12), Some(1.0), TransportMode::Walk).is_err(), "already there");
        assert!(r.start_move(a, x, Instant::at_minute(12), None, TransportMode::Walk).is_err());
        assert_eq!(r.events_since(Instant::at_minute(11), Some(y)).len(), 1);
    }

    #[test]
    fn settle_order_and_free() {
        let mut r = WhereaboutsRegistry::new();
        let (a, b) = (ActorId::Person(PersonId(2)), ActorId::Person(PersonId(1)));
        r.place(a, PlaceId(1), None, None).unwrap();
        r.place(b, PlaceId(1), None, None).unwrap();
        r.start_move(a, PlaceId(2), Instant::at_minute(0), Some(3.0), TransportMode::Walk).unwrap();
        r.start_move(b, PlaceId(2), Instant::at_minute(0), Some(5.0), TransportMode::Walk).unwrap();
        let ev = r.settle(Instant::at_minute(100));
        assert_eq!(ev[0].person, a);
        assert_eq!(ev[0].t, Instant::at_minute(3), "stamped with the arrival minute");
        assert_eq!(ev[1].t, Instant::at_minute(5));
        assert_eq!(r.free_at(a, Instant::at_minute(100), None, None), (true, None));
        assert_eq!(r.free_at(a, Instant::at_minute(100), Some(Instant::at_minute(200)), None).1, Some(NotFree::Busy { from: Instant::at_minute(200) }));
        assert_eq!(r.free_at(a, Instant::at_minute(100), None, Some(PlaceId(7))).1, Some(NotFree::Elsewhere));
        assert_eq!(r.free_at(ActorId::Person(PersonId(9)), Instant::at_minute(0), None, None).1, Some(NotFree::Unknown));
    }
}
