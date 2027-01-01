//! Whereabouts registry (s09 3.6): the authoritative "where is everybody", with no instantaneous moves
//! (transits) and the trail of everybody: placements, departures and arrivals with their times.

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

/// A movement event. `Left` with `to: None` leaves the site for another one (`WhereaboutsRegistry::depart`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveEvent {
    pub t: Instant,
    pub person: ActorId,
    pub kind: MoveEventKind,
    pub place: PlaceId,
    pub to: Option<PlaceId>,
}

/// \[NEW\] Where somebody was at one instant (`WhereaboutsRegistry::spot_at`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    At(PlaceId),
    /// On the way between two places of the site.
    OnTheWay,
    /// Not at the site he lives at now: before he came to it, or on the road between two sites.
    Away,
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
/// Serialized as `{"people": [[actor, row], ...], "trail": [[actor, [event, ...]], ...]}` (sorted pairs, so
/// plain serde_json and canonical JSON both accept it).
///
/// \[NEW\] (DECISIONS 65) The trail holds the movements of each actor in time order and is part of a save:
/// what happens at an hour of a day is judged after the day, by where people were at that hour
/// (`spot_at`). The last event of a trail always agrees with the row of the actor: a movement at a time
/// before events already noted takes their place. An actor placed without a time has no trail, he has
/// always been where his row is. The host drops what it has judged (`prune_before`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct WhereaboutsRegistry {
    #[serde(with = "we_contracts::validate::pairs")]
    people: BTreeMap<ActorId, Whereabout>,
    #[serde(with = "we_contracts::validate::pairs")]
    trail: BTreeMap<ActorId, Vec<MoveEvent>>,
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

    /// Notes a movement; one at an earlier time than events already noted takes their place.
    fn note(&mut self, e: MoveEvent) {
        let trail = self.trail.entry(e.person).or_default();
        while trail.last().is_some_and(|x| x.t > e.t) {
            trail.pop();
        }
        trail.push(e);
    }

    /// Initial placement only; a person already present is an error. Event Placed when a time is given;
    /// without one the person has always been there, and an older trail of his is dropped.
    pub fn place(
        &mut self,
        p: ActorId,
        at: PlaceId,
        pos: Option<Xy>,
        t: Option<Instant>,
    ) -> SpaceResult<()> {
        if self.people.contains_key(&p) {
            return Err(SpaceError::AlreadyPlaced(p.to_string()));
        }
        self.people.insert(
            p,
            Whereabout {
                person: p,
                place: at,
                pos,
                transit: None,
            },
        );
        match t {
            Some(t) => self.note(MoveEvent {
                t,
                person: p,
                kind: MoveEventKind::Placed,
                place: at,
                to: None,
            }),
            None => {
                self.trail.remove(&p);
            }
        }
        Ok(())
    }

    /// \[NEW\] Puts a person into a place at once at the time `t`, wherever he was before (a journey under way
    /// ends); one without a row is placed.
    pub fn relocate(&mut self, p: ActorId, to: PlaceId, pos: Option<Xy>, t: Instant) {
        let old = self.people.insert(
            p,
            Whereabout {
                person: p,
                place: to,
                pos,
                transit: None,
            },
        );
        if let Some(w) = old.filter(|w| w.transit.is_none() && w.place != to) {
            self.note(MoveEvent {
                t,
                person: p,
                kind: MoveEventKind::Left,
                place: w.place,
                to: Some(to),
            });
        }
        self.note(MoveEvent {
            t,
            person: p,
            kind: MoveEventKind::Placed,
            place: to,
            to: None,
        });
    }

    /// \[NEW\] A person walks to `to`: he leaves at `depart` and is there at `arrive`. The row names `to` at once (it is
    /// the place at the end of what he has decided); where he is at an instant of the world is `place_at`.
    pub fn walk(
        &mut self,
        p: ActorId,
        to: PlaceId,
        pos: Option<Xy>,
        depart: Instant,
        arrive: Instant,
    ) {
        let from = self
            .people
            .get(&p)
            .filter(|w| w.transit.is_none() && w.place != to)
            .map(|w| w.place);
        let Some(from) = from.filter(|_| arrive > depart) else {
            return self.relocate(p, to, pos, arrive);
        };
        self.people.insert(
            p,
            Whereabout {
                person: p,
                place: to,
                pos,
                transit: None,
            },
        );
        self.note(MoveEvent {
            t: depart,
            person: p,
            kind: MoveEventKind::Left,
            place: from,
            to: Some(to),
        });
        self.note(MoveEvent {
            t: arrive,
            person: p,
            kind: MoveEventKind::Arrived,
            place: to,
            to: None,
        });
    }

    /// \[NEW\] The place a person is in at `t` by his trail; None on the way, away or unknown.
    pub fn place_at(&self, p: ActorId, t: Instant) -> Option<PlaceId> {
        match self.spot_at(p, t) {
            Some(Spot::At(x)) => Some(x),
            _ => None,
        }
    }

    /// \[NEW\] Everybody who is in a place at `t`, in actor order.
    pub fn present_at(&self, place: PlaceId, t: Instant) -> Vec<ActorId> {
        self.people
            .keys()
            .copied()
            .filter(|p| self.place_at(*p, t) == Some(place))
            .collect()
    }

    /// \[NEW\] Who came to `place` or left it in (from, to], by the trails: in the order of time, then of actors.
    pub fn moves_at(&self, place: PlaceId, from: Instant, to: Instant) -> Vec<&MoveEvent> {
        let mut out: Vec<&MoveEvent> = self
            .trail
            .values()
            .flatten()
            .filter(|e| e.place == place && e.t > from && e.t <= to)
            .collect();
        out.sort_by_key(|e| (e.t, e.person));
        out
    }

    /// \[NEW\] The home `old` of a person is registered as `new` from now on (a rebuilt place graph, DECISIONS 65). He
    /// did not move: his row and his whole trail name `new` where they named `old`, and nothing is noted. A position
    /// inside the old home means nothing in the new one and is dropped.
    pub fn rehome(&mut self, p: ActorId, old: PlaceId, new: PlaceId) {
        let swap = |x: &mut PlaceId| {
            if *x == old {
                *x = new;
            }
        };
        if let Some(w) = self.people.get_mut(&p) {
            if w.place == old {
                w.pos = None;
            }
            swap(&mut w.place);
            if let Some(t) = w.transit.as_mut() {
                swap(&mut t.frm);
                swap(&mut t.to);
            }
        }
        for e in self.trail.get_mut(&p).into_iter().flatten() {
            swap(&mut e.place);
            if let Some(to) = e.to.as_mut() {
                swap(to);
            }
        }
    }

    /// \[NEW\] A person leaves the site for another one at the time `t`: he is in no place until he is placed
    /// there. The row he had; None = he had none, and nothing is noted.
    pub fn depart(&mut self, p: ActorId, t: Instant) -> Option<Whereabout> {
        let w = self.people.remove(&p)?;
        self.note(MoveEvent {
            t,
            person: p,
            kind: MoveEventKind::Left,
            place: w.place,
            to: None,
        });
        Some(w)
    }

    /// Start a journey of max(1, ceil(minutes)) whole minutes; the person is then in no place.
    pub fn start_move(
        &mut self,
        p: ActorId,
        to: PlaceId,
        now: Instant,
        minutes: Option<f64>,
        mode: TransportMode,
    ) -> SpaceResult<Transit> {
        let w = self
            .people
            .get_mut(&p)
            .ok_or_else(|| SpaceError::UnknownPerson(p.to_string()))?;
        if w.transit.is_some() {
            return Err(SpaceError::InTransit(p.to_string()));
        }
        if w.place == to {
            return Err(SpaceError::AlreadyThere(p.to_string()));
        }
        let m = minutes
            .filter(|m| m.is_finite() && *m >= 0.0)
            .ok_or_else(|| SpaceError::NoMinutes(p.to_string()))?;
        let dur = (m.ceil() as i64).max(crate::consts::MIN_STEP_MIN);
        let tr = Transit {
            frm: w.place,
            to,
            depart: now,
            arrive: now.saturating_add(Span::minutes(dur)),
            mode: mode.travel(),
        };
        w.transit = Some(tr.clone());
        w.pos = None;
        self.note(MoveEvent {
            t: now,
            person: p,
            kind: MoveEventKind::Left,
            place: tr.frm,
            to: Some(to),
        });
        Ok(tr)
    }

    /// Route and time the move from the graph, then start it. Ok(None) when there is no route.
    pub fn move_by_graph(
        &mut self,
        g: &PlaceGraph,
        p: ActorId,
        to: PlaceId,
        now: Instant,
        speed: &dyn SpeedFn,
        actor: Option<&crate::doors::DoorActor>,
        opts: &PathOpts,
    ) -> SpaceResult<Option<Transit>> {
        let from = self
            .people
            .get(&p)
            .ok_or_else(|| SpaceError::UnknownPerson(p.to_string()))?
            .place;
        let r = route(g, from, to, opts);
        if !r.ok {
            return Ok(None);
        }
        let t = route_minutes(g, &r, speed, actor, None, opts)?;
        self.start_move(p, to, now, Some(t.minutes), TransportMode::Walk)
            .map(Some)
    }

    /// Arrivals due by 'now', sorted by (arrive, person).
    pub fn arrive_due(&self, now: Instant) -> Vec<(Instant, ActorId, PlaceId)> {
        let mut v: Vec<(Instant, ActorId, PlaceId)> = self
            .people
            .values()
            .filter_map(|w| {
                w.transit
                    .as_ref()
                    .filter(|t| t.arrive <= now)
                    .map(|t| (t.arrive, w.person, t.to))
            })
            .collect();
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
                let e = MoveEvent {
                    t,
                    person: p,
                    kind: MoveEventKind::Arrived,
                    place: to,
                    to: None,
                };
                self.note(e.clone());
                out.push(e);
            }
        }
        out
    }

    pub fn where_is(&self, p: ActorId) -> Option<&Whereabout> {
        self.people.get(&p)
    }

    /// The place his row names: where he stands, or where the walk he has decided on ends (`walk`). Where he IS at an
    /// instant is `place_at`, and for the people of the world `we_sim::agents::where_at`. None in transit or unknown.
    pub fn bound_for(&self, p: ActorId) -> Option<PlaceId> {
        self.people
            .get(&p)
            .filter(|w| w.transit.is_none())
            .map(|w| w.place)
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
    pub fn free_at(
        &self,
        p: ActorId,
        t: Instant,
        busy_until: Option<Instant>,
        place: Option<PlaceId>,
    ) -> (bool, Option<NotFree>) {
        let Some(w) = self.people.get(&p) else {
            return (false, Some(NotFree::Unknown));
        };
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

    /// Events at or after t in time order, optionally only those at a place (place or destination).
    pub fn events_since(&self, t: Instant, place: Option<PlaceId>) -> Vec<&MoveEvent> {
        self.events()
            .into_iter()
            .filter(|e| e.t >= t && place.is_none_or(|p| e.place == p || e.to == Some(p)))
            .collect()
    }

    /// Every event of the trails, in time order.
    pub fn events(&self) -> Vec<&MoveEvent> {
        let mut v: Vec<&MoveEvent> = self.trail.values().flatten().collect();
        v.sort_by_key(|e| e.t);
        v
    }

    /// \[NEW\] Where a person was at `t`, by his trail: after the last event up to `t`, or, before the first
    /// one kept, where that one found him. Arrivals count once they are settled. None = he has neither a
    /// trail nor a row.
    pub fn spot_at(&self, p: ActorId, t: Instant) -> Option<Spot> {
        let trail = self.trail.get(&p).map_or(&[][..], Vec::as_slice);
        let n = trail.partition_point(|e| e.t <= t);
        let leaves = |e: &MoveEvent| e.kind == MoveEventKind::Left && e.to.is_none();
        // Whoever left the site he was at after `t` was not at the present one yet.
        if trail[n..].iter().any(leaves) {
            return Some(Spot::Away);
        }
        match (n.checked_sub(1).map(|i| &trail[i]), trail.first()) {
            (Some(e), _) if leaves(e) => Some(Spot::Away),
            (Some(e), _) if e.kind == MoveEventKind::Left => Some(Spot::OnTheWay),
            (Some(e), _) | (None, Some(e)) => Some(Spot::At(e.place)),
            (None, None) => self.people.get(&p).map(|w| {
                if w.transit.is_some() {
                    Spot::OnTheWay
                } else {
                    Spot::At(w.place)
                }
            }),
        }
    }

    /// \[NEW\] The walk between two places of the site a person is on at `t`, by his trail; None = he is on none. One that was
    /// broken off ended where it was broken off: he was there at the instant of the movement after it.
    pub fn walk_at(&self, p: ActorId, t: Instant) -> Option<Transit> {
        let trail = self.trail.get(&p).map_or(&[][..], Vec::as_slice);
        let n = trail.partition_point(|e| e.t <= t);
        let under_way = self.people.get(&p).and_then(|w| w.transit.as_ref());
        let Some(left) = n.checked_sub(1).map(|i| &trail[i]) else {
            return under_way.filter(|_| trail.is_empty()).cloned();
        };
        let to = left.to.filter(|_| left.kind == MoveEventKind::Left)?;
        let arrive = match trail.get(n) {
            Some(next) => next.t,
            None => under_way.filter(|w| w.to == to)?.arrive,
        };
        Some(Transit {
            frm: left.place,
            to,
            depart: left.t,
            arrive,
            mode: under_way.map_or_else(Default::default, |w| w.mode),
        })
    }

    /// \[NEW\] The times inside (from, to) at which a person moved, in order: between two of them
    /// `spot_at` does not change.
    pub fn moves_between(&self, p: ActorId, from: Instant, to: Instant) -> Vec<Instant> {
        self.trail
            .get(&p)
            .into_iter()
            .flatten()
            .map(|e| e.t)
            .filter(|t| *t > from && *t < to)
            .collect()
    }

    /// Forgets the movements before `t` of the actors `of` holds for (bounded memory; the world ledger keeps
    /// them). The last one up to `t` of each stays: it says where he was at `t`.
    pub fn prune_before(&mut self, t: Instant, of: impl Fn(ActorId) -> bool) {
        for (p, trail) in &mut self.trail {
            if of(*p) {
                let n = trail.partition_point(|e| e.t <= t);
                trail.drain(..n.saturating_sub(1));
            }
        }
    }

    pub fn len(&self) -> usize {
        self.people.len()
    }
    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }
    /// Remove a person (death, leaving the world) with his trail.
    pub fn remove(&mut self, p: ActorId) -> Option<Whereabout> {
        self.trail.remove(&p);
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
        let t = r
            .start_move(a, y, Instant::at_minute(10), Some(0.5), TransportMode::Walk)
            .unwrap();
        assert_eq!(t.arrive, Instant::at_minute(11));
        assert!(
            r.start_move(a, y, Instant::at_minute(10), Some(0.5), TransportMode::Walk)
                .is_err(),
            "double start"
        );
        assert!(
            [x, y].map(|p| r.present_at(p, Instant::at_minute(10))) == [vec![], vec![]],
            "in transit, in no place"
        );
        assert!(r.settle(Instant::at_minute(10)).is_empty());
        let ev = r.settle(Instant::at_minute(11));
        assert_eq!(ev.len(), 1);
        assert_eq!(r.present_at(y, Instant::at_minute(11)), vec![a]);
        let kinds: Vec<MoveEventKind> = r.events().iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![
                MoveEventKind::Placed,
                MoveEventKind::Left,
                MoveEventKind::Arrived
            ]
        );
        assert!(
            r.start_move(a, y, Instant::at_minute(12), Some(1.0), TransportMode::Walk)
                .is_err(),
            "already there"
        );
        assert!(r
            .start_move(a, x, Instant::at_minute(12), None, TransportMode::Walk)
            .is_err());
        assert_eq!(r.events_since(Instant::at_minute(11), Some(y)).len(), 1);
    }

    /// space-place-graph#0: the trail tells where somebody was at any minute, survives a save and a prune,
    /// and does not claim that a traveller was at the site he came to before he came.
    #[test]
    fn the_trail_tells_where_somebody_was() {
        let mut r = WhereaboutsRegistry::new();
        let a = ActorId::Person(PersonId(1));
        let (home, field, inn) = (PlaceId(1), PlaceId(2), PlaceId(3));
        let m = Instant::at_minute;
        assert_eq!(r.spot_at(a, m(0)), None, "unknown");
        r.place(a, home, None, None).unwrap();
        assert_eq!(r.spot_at(a, m(5)), Some(Spot::At(home)), "always there");
        r.start_move(a, field, m(100), Some(20.0), TransportMode::Walk)
            .unwrap();
        r.settle(m(500));
        r.relocate(a, home, None, m(300));
        let day = [
            (99, Spot::At(home)),
            (100, Spot::OnTheWay),
            (119, Spot::OnTheWay),
            (120, Spot::At(field)),
            (299, Spot::At(field)),
            (300, Spot::At(home)),
            (900, Spot::At(home)),
        ];
        let mut saved: WhereaboutsRegistry =
            serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(saved, r);
        for (t, want) in day {
            assert_eq!(saved.spot_at(a, m(t)), Some(want), "minute {t}");
        }
        assert_eq!(saved.moves_between(a, m(100), m(300)), vec![m(120)]);
        saved.prune_before(m(200), |_| false);
        assert_eq!(saved, r, "nobody was asked for");
        saved.prune_before(m(200), |p| p == a);
        assert_eq!(saved.events().first().map(|e| e.t), Some(m(120)));
        for (t, want) in day.into_iter().filter(|(t, _)| *t >= 200) {
            assert_eq!(
                saved.spot_at(a, m(t)),
                Some(want),
                "minute {t} after the prune"
            );
        }
        // To another site: away from the departure on, and at the new site never before the arrival.
        r.depart(a, m(1000)).unwrap();
        assert_eq!(r.spot_at(a, m(1500)), Some(Spot::Away));
        r.relocate(a, inn, None, m(2000));
        assert_eq!(
            [900, 1000, 1999].map(|t| r.spot_at(a, m(t))),
            [Some(Spot::Away); 3]
        );
        assert_eq!(r.spot_at(a, m(2000)), Some(Spot::At(inn)));
        assert!(r.depart(ActorId::Person(PersonId(2)), m(0)).is_none());
    }

    #[test]
    fn a_walker_is_on_the_way_until_he_arrives() {
        let mut r = WhereaboutsRegistry::new();
        let a = ActorId::Person(PersonId(1));
        let (home, field) = (PlaceId(1), PlaceId(2));
        let m = Instant::at_minute;
        r.place(a, home, None, None).unwrap();
        r.walk(a, field, None, m(100), m(120));
        let day = [
            (99, Spot::At(home)),
            (100, Spot::OnTheWay),
            (119, Spot::OnTheWay),
            (120, Spot::At(field)),
        ];
        for (t, want) in day {
            assert_eq!(r.spot_at(a, m(t)), Some(want), "minute {t}");
        }
        let half = r.walk_at(a, m(110)).expect("he walks");
        assert_eq!((half.frm, half.to), (home, field));
        assert_eq!(half.progress(m(110)), 0.5);
        assert!([99, 120].iter().all(|t| r.walk_at(a, m(*t)).is_none()));
        assert_eq!(r.bound_for(a), Some(field), "the row names the end at once");
        assert_eq!(
            (
                r.place_at(a, m(99)),
                r.place_at(a, m(119)),
                r.place_at(a, m(120))
            ),
            (Some(home), None, Some(field))
        );
        assert!(r.present_at(field, m(119)).is_empty() && r.present_at(home, m(119)).is_empty());
        assert_eq!(r.present_at(field, m(120)), [a]);
        // broken off half way: he never came to the field
        r.relocate(a, home, None, m(110));
        assert_eq!(r.spot_at(a, m(109)), Some(Spot::OnTheWay));
        for t in [115, 125] {
            assert_eq!(r.spot_at(a, m(t)), Some(Spot::At(home)), "minute {t}");
        }
        // a walk of no time, or of one who has no row, is a change of place
        r.walk(a, field, None, m(200), m(200));
        let b = ActorId::Person(PersonId(2));
        r.walk(b, field, None, m(150), m(160));
        assert_eq!(r.present_at(field, m(200)), [a, b]);
    }

    /// The trail agrees with the row: a movement noted for an earlier time takes the place of later ones.
    #[test]
    fn an_earlier_movement_replaces_the_later_ones() {
        let mut r = WhereaboutsRegistry::new();
        let a = ActorId::Person(PersonId(1));
        r.relocate(a, PlaceId(1), None, Instant::at_minute(10));
        r.relocate(a, PlaceId(2), None, Instant::at_minute(50));
        r.relocate(a, PlaceId(3), None, Instant::at_minute(30));
        assert_eq!(r.bound_for(a), Some(PlaceId(3)));
        assert_eq!(
            r.spot_at(a, Instant::at_minute(60)),
            Some(Spot::At(PlaceId(3)))
        );
        assert_eq!(
            r.spot_at(a, Instant::at_minute(20)),
            Some(Spot::At(PlaceId(1)))
        );
        // The movement of minute 50 is gone; the places above alone would not show it.
        assert_eq!(
            r.moves_between(a, Instant::at_minute(0), Instant::at_minute(100)),
            [10, 30, 30].map(Instant::at_minute)
        );
    }

    /// DECISIONS 65: another home in a rebuilt place graph takes the place of the old one in the row and the
    /// trail of a person, and is no movement. Nobody else is touched.
    #[test]
    fn a_new_home_is_no_movement() {
        let mut r = WhereaboutsRegistry::new();
        let (a, b, c) = (
            ActorId::Person(PersonId(1)),
            ActorId::Person(PersonId(2)),
            ActorId::Person(PersonId(3)),
        );
        let (home, field, new) = (PlaceId(1), PlaceId(2), PlaceId(3));
        let m = Instant::at_minute;
        r.relocate(a, home, None, m(10));
        r.start_move(a, field, m(100), Some(20.0), TransportMode::Walk)
            .unwrap();
        r.settle(m(200));
        r.relocate(a, home, Some(Xy::new(1.0, 2.0)), m(300));
        r.relocate(b, home, None, m(10));
        let moves = r.moves_between(a, m(0), m(1000));
        assert_eq!(moves, [10, 100, 120, 300, 300].map(m));
        r.rehome(a, home, new);
        let day = [
            (50, Spot::At(new)),
            (110, Spot::OnTheWay),
            (200, Spot::At(field)),
            (400, Spot::At(new)),
        ];
        for (t, want) in day {
            assert_eq!(r.spot_at(a, m(t)), Some(want), "minute {t}");
        }
        assert_eq!(r.moves_between(a, m(0), m(1000)), moves);
        assert_eq!(r.bound_for(a), Some(new));
        assert_eq!(
            r.where_is(a).and_then(|w| w.pos),
            None,
            "a position in the old home"
        );
        assert_eq!(
            (r.bound_for(b), r.spot_at(b, m(50))),
            (Some(home), Some(Spot::At(home)))
        );

        // Who is on the way home arrives at the new one.
        r.relocate(c, field, None, m(10));
        r.start_move(c, home, m(400), Some(20.0), TransportMode::Walk)
            .unwrap();
        r.rehome(c, home, new);
        r.settle(m(500));
        assert_eq!(r.bound_for(c), Some(new));

        // Without a trail there is only the row.
        let mut r = WhereaboutsRegistry::new();
        r.place(a, home, None, None).unwrap();
        r.rehome(a, home, new);
        assert_eq!(
            (r.bound_for(a), r.spot_at(a, m(5))),
            (Some(new), Some(Spot::At(new)))
        );
        assert!(r.events().is_empty());
    }

    #[test]
    fn settle_order_and_free() {
        let mut r = WhereaboutsRegistry::new();
        let (a, b) = (ActorId::Person(PersonId(2)), ActorId::Person(PersonId(1)));
        r.place(a, PlaceId(1), None, None).unwrap();
        r.place(b, PlaceId(1), None, None).unwrap();
        r.start_move(
            a,
            PlaceId(2),
            Instant::at_minute(0),
            Some(3.0),
            TransportMode::Walk,
        )
        .unwrap();
        r.start_move(
            b,
            PlaceId(2),
            Instant::at_minute(0),
            Some(5.0),
            TransportMode::Walk,
        )
        .unwrap();
        let ev = r.settle(Instant::at_minute(100));
        assert_eq!(ev[0].person, a);
        assert_eq!(
            ev[0].t,
            Instant::at_minute(3),
            "stamped with the arrival minute"
        );
        assert_eq!(ev[1].t, Instant::at_minute(5));
        assert_eq!(
            r.free_at(a, Instant::at_minute(100), None, None),
            (true, None)
        );
        assert_eq!(
            r.free_at(
                a,
                Instant::at_minute(100),
                Some(Instant::at_minute(200)),
                None
            )
            .1,
            Some(NotFree::Busy {
                from: Instant::at_minute(200)
            })
        );
        assert_eq!(
            r.free_at(a, Instant::at_minute(100), None, Some(PlaceId(7)))
                .1,
            Some(NotFree::Elsewhere)
        );
        assert_eq!(
            r.free_at(
                ActorId::Person(PersonId(9)),
                Instant::at_minute(0),
                None,
                None
            )
            .1,
            Some(NotFree::Unknown)
        );
    }
}
