//! World-level action hooks (w2 10, world_hooks): pure adapters that world-scale actions ask
//! outside any scene. In Rust they are the methods of a [`WorldActionContext`] over the world
//! state, the oracles and the settlement's place graph (no global hook table, nothing installed:
//! a foreign hook can never be overwritten).

use std::collections::BTreeMap;
use we_contracts::config::SpaceConfig;
use we_contracts::effect::Effect;
use we_contracts::keys::{DoorId, ItemId, PlaceId, SpeciesId};
use we_contracts::scales::{PlaceKind, TravelMode};
use we_contracts::space::{Place, PlaceGraph, Transit};
use we_core::id::{ActorId, PersonId};
use we_core::time::{Instant, Span};
use we_sim::{WorldOracles, WorldState};
use we_space::graph::PathOpts;
use we_space::public::DayAt;

/// Why a world hook refuses.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HookRefusal {
    /// The actor is not a person of the world.
    UnknownActor,
    /// The place is not of the wanted kind.
    WrongPlace,
    /// The place is closed now (opening hours).
    Closed,
    /// The needed item is not in the actor's stock.
    NoItem,
    /// The actor's species has fewer hands than needed.
    NoHands,
    /// The target place, door or item is unknown.
    UnknownTarget,
    /// The actor is already at the target place.
    AlreadyThere,
    /// No path (or an infinite one) to the target.
    NoPath,
}

impl HookRefusal {
    /// Stable code of the refusal.
    pub fn code(self) -> &'static str {
        match self {
            HookRefusal::UnknownActor => "actor_unknown",
            HookRefusal::WrongPlace => "place_kind",
            HookRefusal::Closed => "closed",
            HookRefusal::NoItem => "no_item",
            HookRefusal::NoHands => "no_hands",
            HookRefusal::UnknownTarget => "target_unknown",
            HookRefusal::AlreadyThere => "already_there",
            HookRefusal::NoPath => "no path",
        }
    }
}

/// What a world action may name as its target (w2 10 `target_known(kind)`).
#[derive(Clone, Debug, PartialEq)]
pub enum TargetQuery {
    /// A place by its label (name or address in the place graph).
    Place(String),
    Door(DoorId),
    Item(ItemId),
}

/// Where a move goes: a place id, or a label resolved over the graph.
#[derive(Clone, Debug, PartialEq)]
pub enum MoveTarget {
    Place(PlaceId),
    Label(String),
}

/// The world action context (w2 10): read-only answers for world-scale actions.
pub struct WorldActionContext<'a> {
    pub st: &'a WorldState,
    pub or: &'a WorldOracles,
    /// Place graph of the actor's settlement; None = unknown (place checks pass, travel is unknown).
    pub graph: Option<&'a PlaceGraph>,
    pub space: SpaceConfig,
    pub path: PathOpts,
}

impl<'a> WorldActionContext<'a> {
    pub fn new(st: &'a WorldState, or: &'a WorldOracles, graph: Option<&'a PlaceGraph>) -> WorldActionContext<'a> {
        WorldActionContext { st, or, graph, space: SpaceConfig::default(), path: PathOpts::default() }
    }

    fn place(&self, id: PlaceId) -> Option<&'a Place> {
        self.graph.and_then(|g| g.place(id).ok())
    }

    /// Where the person stands (whereabouts registry), None = unknown.
    pub fn place_of(&self, actor: PersonId) -> Option<PlaceId> {
        self.st.whereabouts.place_of(ActorId::Person(actor))
    }

    /// The local calendar moment of the person's settlement.
    pub fn day_at(&self, actor: PersonId, at: Instant) -> DayAt {
        let lt = self.st.clock_of(actor).local(at);
        DayAt { day: lt.day.0, minute: lt.minute, day_min: lt.day_minutes, week_offset: we_sim::time::week_calendar(self.st.seed).offset }
    }

    /// Is the place open now (opening hours of its kind, work days for shift kinds).
    pub fn open_now(&self, actor: PersonId, place: &Place, at: Instant) -> bool {
        we_space::public::open_at(place.kind, &self.day_at(actor, at), &self.space)
    }

    /// `place_ok(actor, place_kind)` (w2 10): where the actor stands unknown -> ok; "room" means a
    /// room or hall tagged home; else the kinds must be equal; then the place must be open now.
    pub fn place_ok(&self, actor: PersonId, want: &str, at: Instant) -> Result<(), HookRefusal> {
        let Some(here) = self.place_of(actor) else { return Ok(()) };
        let Some(p) = self.place(here) else { return Ok(()) };
        let kind_ok = if want == "room" {
            matches!(p.kind, PlaceKind::Room | PlaceKind::Hall) && p.tags.iter().any(|t| t.as_str() == we_space::graph::tags::HOME)
        } else {
            want.parse::<PlaceKind>().is_ok_and(|k| k == p.kind)
        };
        if !kind_ok {
            return Err(HookRefusal::WrongPlace);
        }
        if !self.open_now(actor, p, at) {
            return Err(HookRefusal::Closed);
        }
        Ok(())
    }

    /// Hands of the actor's species \[NEW\], by the rule of the free acts and the scenes
    /// (`population::hands_of`); None = no such person. A species the biosphere does not list has
    /// human hands. This context is read-only and cannot record that gap (`world.dispatch.species`):
    /// `population::actor_of` and the act facts of the host do. Creatures are not persons and never
    /// reach the world-scale hooks.
    pub fn species_hands(&self, actor: PersonId) -> Option<u8> {
        self.st.people.get(actor)?;
        Some(match crate::population::native_profile(self.st, self.or, actor) {
            Ok(Some(p)) => crate::population::hands_of(p),
            Ok(None) | Err(_) => we_acts::human_caps().hands,
        })
    }

    /// `needs_check(actor, {item, hands})` (w2 10): the item counter > 0 and the species hands >= needed.
    pub fn needs_check(&self, actor: PersonId, item: Option<&str>, hands: u8) -> Result<(), HookRefusal> {
        let have = self.species_hands(actor).ok_or(HookRefusal::UnknownActor)?;
        if let Some(i) = item {
            if !self.has_item(actor, i) {
                return Err(HookRefusal::NoItem);
            }
        }
        if have < hands {
            return Err(HookRefusal::NoHands);
        }
        Ok(())
    }

    /// `has_item` (w2 10): the economy counter of the good is > 0; \[NEW\] or an item of that
    /// spec is carried (the gear registry counts as a stock too).
    pub fn has_item(&self, actor: PersonId, good: &str) -> bool {
        let Some(p) = self.st.people.get(actor) else { return false };
        let counted = we_contracts::keys::GoodId::new(good).is_ok_and(|g| p.econ.stock.count(&g) > 0);
        counted || self.st.items.on(ActorId::Person(actor)).iter().any(|it| it.spec.as_str() == good)
    }

    /// `item_kg` (w2 10): catalogue mass of an item spec (gear catalogue, else the item table).
    pub fn item_kg(&self, spec: &str) -> Option<f64> {
        we_sim::gear::mass_kg(spec).or_else(|| we_space::items::mass_of(spec).map(|(kg, _)| kg))
    }

    /// `species_of` (w2 10): the species of a person (None = no person, or none recorded).
    pub fn species_of(&self, actor: PersonId) -> Option<SpeciesId> {
        self.st.people.get(actor)?.core.species
    }

    /// Resolves a place label over the graph: an exact name, else an exact address; ties by id.
    pub fn resolve_label(&self, label: &str) -> Option<PlaceId> {
        let g = self.graph?;
        let mut by_name: Vec<PlaceId> = g.places.iter().filter(|p| p.name == label).map(|p| p.id).collect();
        if by_name.is_empty() {
            by_name = g.places.iter().filter(|p| p.address.as_deref() == Some(label)).map(|p| p.id).collect();
        }
        by_name.sort();
        by_name.first().copied()
    }

    /// `target_known(kind)` (w2 10): a place label resolves; a door exists in the graph; an item is held.
    pub fn target_known(&self, actor: PersonId, q: &TargetQuery) -> bool {
        match q {
            TargetQuery::Place(l) => self.resolve_label(l).is_some(),
            TargetQuery::Door(d) => self.graph.is_some_and(|g| g.door(*d).is_ok()),
            TargetQuery::Item(i) => self.st.items.on(ActorId::Person(actor)).iter().any(|it| it.id == *i),
        }
    }

    /// Walking speed of the person, m/s: the body's walk on flat ground with the carried gear,
    /// else the default walk (we-space `WALK_KMH`).
    pub fn walk_ms(&self, actor: PersonId, at: Instant) -> f64 {
        let fallback = we_space::transport::WALK_KMH / 3.6;
        let Some(body) = self.st.people.get(actor).and_then(|p| p.body.as_ref()) else { return fallback };
        let view = body.mover_view(we_sim::gear::gear_kg(self.st, actor), &self.st.step_ctx(actor, at), &self.or.body);
        let v = we_body::locomotion::speed_ms(&view, we_body::locomotion::Gait::Walk, &we_body::locomotion::MoveEnv::default(), &self.or.body);
        if v.is_finite() && v > 0.0 {
            v
        } else {
            fallback
        }
    }

    /// `travel.minutes(from, to)` (w2 10): road minutes over the place graph at the person's
    /// walking speed; 0 when from == to; None without a graph or a route.
    pub fn travel_minutes(&self, actor: PersonId, from: PlaceId, to: PlaceId, at: Instant) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        let g = self.graph?;
        let r = we_space::route::route(g, from, to, &self.path);
        if !r.ok {
            return None;
        }
        let v = self.walk_ms(actor, at);
        let speed = move |_k: we_contracts::scales::LinkKind, _m: we_contracts::scales::PlaceMedium, _p: &Place| Some(v);
        let t = we_space::route::route_minutes(g, &r, &speed, None, None, &self.path).ok()?;
        (t.minutes.is_finite() && t.minutes >= 0.0).then_some(t.minutes)
    }

    /// `whereabouts.start_move` (w2 10): resolves the target place; the minutes are the fixed
    /// result when given, else ceil(road minutes); no or infinite minutes -> "no path"; already
    /// there -> refused; else the transit effect (on foot) departing now.
    pub fn start_move(&self, actor: PersonId, to: &MoveTarget, fixed_min: Option<f64>, now: Instant) -> Result<Effect, HookRefusal> {
        if self.st.people.get(actor).is_none() {
            return Err(HookRefusal::UnknownActor);
        }
        let dest = match to {
            MoveTarget::Place(p) => *p,
            MoveTarget::Label(l) => self.resolve_label(l).ok_or(HookRefusal::UnknownTarget)?,
        };
        let from = self.place_of(actor).ok_or(HookRefusal::NoPath)?;
        if from == dest {
            return Err(HookRefusal::AlreadyThere);
        }
        let minutes = match fixed_min {
            Some(m) => Some(m),
            None => self.travel_minutes(actor, from, dest, now).map(|m| m.ceil()),
        };
        let m = minutes.filter(|m| m.is_finite() && *m >= 0.0).ok_or(HookRefusal::NoPath)?;
        let arrive = now.saturating_add(Span::minutes(m.ceil() as i64));
        Ok(Effect::Transit { who: ActorId::Person(actor), transit: Transit { frm: from, to: dest, depart: now, arrive, mode: TravelMode::Foot } })
    }

    /// All answers of one person at once, for audits and tests: (hook, answer) rows in name order.
    pub fn summary(&self, actor: PersonId, at: Instant) -> BTreeMap<&'static str, String> {
        let mut out = BTreeMap::new();
        out.insert("hands", format!("{:?}", self.species_hands(actor)));
        out.insert("place", format!("{:?}", self.place_of(actor)));
        out.insert("species", format!("{:?}", self.species_of(actor)));
        out.insert("walk_ms", format!("{:.3}", self.walk_ms(actor, at)));
        out
    }
}
