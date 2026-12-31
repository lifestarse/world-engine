//! World-level action hooks (w2 10, world_hooks): pure adapters that world-scale actions ask
//! outside any scene. In Rust they are the methods of a [`WorldActionContext`] over the world
//! state, the oracles and the settlement's place graph (no global hook table, nothing installed:
//! a foreign hook can never be overwritten).

use std::collections::BTreeMap;
use we_contracts::config::SpaceConfig;
use we_contracts::effect::Effect;
use we_contracts::keys::{DoorId, ItemId, PlaceId, SpecKey, SpeciesId};
use we_contracts::scales::{PlaceKind, TravelMode};
use we_contracts::space::{Address, Place, PlaceGraph, Transit};
use we_core::id::{ActorId, PersonId};
use we_core::time::{Instant, Span};
use we_mind::person::verbs::OpenKind;
use we_sim::oracles::{walk_minutes, WalkPace};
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
    /// No path (or an infinite one) to the target, or the actor cannot walk it.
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
    /// A place by its label (key, name or address in the place graph).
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
///
/// No crate builds one outside tests yet. The moves of the running world take their minutes from
/// `WorldOracles::road_minutes`, which shares the road rule `we_sim::oracles::walk_minutes` with
/// [`WorldActionContext::travel_minutes`].
pub struct WorldActionContext<'a> {
    pub st: &'a WorldState,
    pub or: &'a WorldOracles,
    /// Place graph of the actor's settlement; None = unknown (place checks pass, travel is unknown).
    pub graph: Option<&'a PlaceGraph>,
    pub space: SpaceConfig,
    pub path: PathOpts,
}

impl<'a> WorldActionContext<'a> {
    pub fn new(
        st: &'a WorldState,
        or: &'a WorldOracles,
        graph: Option<&'a PlaceGraph>,
    ) -> WorldActionContext<'a> {
        WorldActionContext {
            st,
            or,
            graph,
            space: SpaceConfig::default(),
            path: PathOpts::default(),
        }
    }

    fn place(&self, id: PlaceId) -> Option<&'a Place> {
        self.graph.and_then(|g| g.place(id).ok())
    }

    /// Where the person is at `at`, None = unknown.
    pub fn place_of(&self, actor: PersonId, at: Instant) -> Option<PlaceId> {
        we_sim::agents::where_at(self.st, actor, at)
    }

    /// The local calendar moment of the person's settlement.
    pub fn day_at(&self, actor: PersonId, at: Instant) -> DayAt {
        let lt = self.st.clock_of(actor).local(at);
        let light = we_sim::lacks::light_at(self.st, actor);
        let hours = |kind: OpenKind| {
            let minute = |part: f64| (part * f64::from(lt.day_minutes)).round() as u32;
            let (from, to) = kind.hours(light).unwrap_or(light);
            (minute(from), minute(to))
        };
        DayAt {
            day: lt.day.0,
            minute: lt.minute,
            day_min: lt.day_minutes,
            stalls: hours(OpenKind::Shop),
            cookshops: hours(OpenKind::Cafe),
        }
    }

    /// Is the place open now (opening hours of its kind).
    pub fn open_now(&self, actor: PersonId, place: &Place, at: Instant) -> bool {
        we_space::public::open_at(place.kind, &self.day_at(actor, at), &self.space)
    }

    /// `place_ok(actor, place_kind)` (w2 10): where the actor stands unknown -> ok; "room" means a
    /// room or hall tagged home; else the kinds must be equal; then the place must be open now.
    pub fn place_ok(&self, actor: PersonId, want: &str, at: Instant) -> Result<(), HookRefusal> {
        let Some(here) = self.place_of(actor, at) else {
            return Ok(());
        };
        let Some(p) = self.place(here) else {
            return Ok(());
        };
        let kind_ok = if want == "room" {
            matches!(p.kind, PlaceKind::Room | PlaceKind::Hall)
                && p.tags
                    .iter()
                    .any(|t| t.as_str() == we_space::graph::tags::HOME)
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
        Some(
            match crate::population::native_profile(self.st, self.or, actor) {
                Ok(Some(p)) => crate::population::hands_of(p),
                Ok(None) | Err(_) => we_acts::human_caps().hands,
            },
        )
    }

    /// `needs_check(actor, {item, hands})` (w2 10): the item counter > 0 and the species hands >= needed.
    pub fn needs_check(
        &self,
        actor: PersonId,
        item: Option<&str>,
        hands: u8,
    ) -> Result<(), HookRefusal> {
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

    /// `has_item` (w2 10): the economy counter of the good is > 0; \[NEW\] or there is food of that spec in the
    /// larder of his purse, his own or his head's; or an item of that spec is carried, also inside a container
    /// on him (the gear registry counts as a stock too).
    pub fn has_item(&self, actor: PersonId, good: &str) -> bool {
        let Some(p) = self.st.people.get(actor) else {
            return false;
        };
        let counted =
            we_contracts::keys::GoodId::new(good).is_ok_and(|g| p.econ.stock.count(&g) > 0);
        let in_larder = SpecKey::new(good).is_ok_and(|spec| {
            let head = we_sim::household::purse_head(self.st, actor);
            let head = head.and_then(|h| self.st.people.get(h));
            [Some(p), head]
                .into_iter()
                .flatten()
                .any(|q| q.econ.larder.grams(&spec) > 0)
        });
        counted
            || in_larder
            || self
                .st
                .items
                .carried(ActorId::Person(actor))
                .iter()
                .any(|it| it.spec.as_str() == good)
    }

    /// `item_kg` (w2 10): catalogue mass of an item spec (gear catalogue, else the item table, else one piece of
    /// a food by its make-up).
    pub fn item_kg(&self, spec: &str) -> Option<f64> {
        we_sim::gear::mass_kg(spec)
            .or_else(|| we_space::items::mass_of(spec).map(|(kg, _)| kg))
            .or_else(|| we_contracts::makeup::of(spec).and_then(|row| row.unit_kg))
    }

    /// `species_of` (w2 10): the species of a person (None = no person, or none recorded).
    pub fn species_of(&self, actor: PersonId) -> Option<SpeciesId> {
        self.st.people.get(actor)?.core.species
    }

    /// Resolves a place label over the graph: the natural key, else an exact display name, else the
    /// address in its text form ("s3.h17.f80", `Address::parse`); ties by id. All rooms of a dwelling
    /// have its address, so an address is the entry: the place whose parent is not at that address.
    pub fn resolve_label(&self, label: &str) -> Option<PlaceId> {
        let g = self.graph?;
        let first =
            |hit: &dyn Fn(&Place) -> bool| g.places.iter().filter(|p| hit(p)).map(|p| p.id).min();
        first(&|p: &Place| p.key == label)
            .or_else(|| first(&|p: &Place| p.name.as_deref() == Some(label)))
            .or_else(|| {
                let at = Some(Address::parse(label)?);
                let parent_at =
                    |p: &Place| p.parent.and_then(|q| self.place(q)).and_then(|q| q.address);
                first(&|p: &Place| p.address == at && parent_at(p) != at)
            })
    }

    /// `target_known(kind)` (w2 10): a place label resolves; a door exists in the graph; an item is held.
    pub fn target_known(&self, actor: PersonId, q: &TargetQuery) -> bool {
        match q {
            TargetQuery::Place(l) => self.resolve_label(l).is_some(),
            TargetQuery::Door(d) => self.graph.is_some_and(|g| g.door(*d).is_ok()),
            TargetQuery::Item(i) => self
                .st
                .items
                .carried(ActorId::Person(actor))
                .iter()
                .any(|it| it.id == *i),
        }
    }

    /// `travel.minutes(from, to)` (w2 10): road minutes over the place graph at the person's own pace
    /// at `at` (`WalkPace`: his body and gear, the ground, weather and light outside), by the same rule
    /// as the roads of a settlement (`we_sim::oracles::walk_minutes`), slowed by the flood water he has to
    /// wade (`we_sim::flood::wading`). 0 when from == to; None without a
    /// graph or a route, and for a person whose speed is unknown or who cannot walk there.
    pub fn travel_minutes(
        &self,
        actor: PersonId,
        from: PlaceId,
        to: PlaceId,
        at: Instant,
    ) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        let site = self.st.people.get(actor)?.core.site;
        let wade = we_sim::flood::wading(
            self.st,
            self.or,
            actor,
            at,
            &we_sim::sky::outside_body_env(self.st, self.or, site, at),
        )?;
        walk_minutes(
            self.graph?,
            from,
            to,
            &WalkPace::of(self.st, self.or, actor, at)?,
            &wade,
            &self.path,
        )
    }

    /// `whereabouts.start_move` (w2 10): resolves the target place; the minutes are the fixed
    /// result when given, else ceil(road minutes); no or infinite minutes -> "no path"; already
    /// there -> refused; else the transit effect (on foot) departing now.
    pub fn start_move(
        &self,
        actor: PersonId,
        to: &MoveTarget,
        fixed_min: Option<f64>,
        now: Instant,
    ) -> Result<Effect, HookRefusal> {
        if self.st.people.get(actor).is_none() {
            return Err(HookRefusal::UnknownActor);
        }
        let dest = match to {
            MoveTarget::Place(p) => *p,
            MoveTarget::Label(l) => self.resolve_label(l).ok_or(HookRefusal::UnknownTarget)?,
        };
        let from = self.place_of(actor, now).ok_or(HookRefusal::NoPath)?;
        if from == dest {
            return Err(HookRefusal::AlreadyThere);
        }
        let minutes = match fixed_min {
            Some(m) => Some(m),
            None => self
                .travel_minutes(actor, from, dest, now)
                .map(|m| m.ceil()),
        };
        let m = minutes
            .filter(|m| m.is_finite() && *m >= 0.0)
            .ok_or(HookRefusal::NoPath)?;
        let arrive = now.saturating_add(Span::minutes(m.ceil() as i64));
        Ok(Effect::Transit {
            who: ActorId::Person(actor),
            transit: Transit {
                frm: from,
                to: dest,
                depart: now,
                arrive,
                mode: TravelMode::Foot,
            },
        })
    }

    /// All answers of one person at once, for audits and tests: (hook, answer) rows in name order.
    pub fn summary(&self, actor: PersonId, at: Instant) -> BTreeMap<&'static str, String> {
        let mut out = BTreeMap::new();
        out.insert("hands", format!("{:?}", self.species_hands(actor)));
        out.insert("place", format!("{:?}", self.place_of(actor, at)));
        out.insert("species", format!("{:?}", self.species_of(actor)));
        out.insert(
            "walk_pace",
            format!("{:?}", WalkPace::of(self.st, self.or, actor, at)),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use we_body::types::LocCause;
    use we_contracts::scales::{Light, LinkKind, PlaceMedium};
    use we_contracts::space::Link;
    use we_core::id::{CellId, SiteId};
    use we_sim::oracles::GraphRoads;
    use we_sim::{PersonInit, SiteState, WeatherOracle, WeatherSample};

    const ROOM: PlaceId = PlaceId(1);
    const HALL: PlaceId = PlaceId(2);
    const STREET: PlaceId = PlaceId(3);
    const SHOP: PlaceId = PlaceId(4);

    /// Constant weather of 0.6 humidity and a light wind; all its precipitation is snow.
    struct Still {
        air_c: f64,
        snow_mm_h: f64,
    }

    impl WeatherOracle for Still {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            Some(WeatherSample {
                air_c: self.air_c,
                rh: 0.6,
                wind_m_s: 1.0,
                cloud: 0.4,
                precip_mm_h: self.snow_mm_h,
                snow_mm_h: self.snow_mm_h,
                fog: false,
            })
        }
    }

    fn spot(id: PlaceId, kind: PlaceKind, light: Light) -> Place {
        Place {
            id,
            key: format!("p{}", id.0),
            kind,
            name: None,
            capacity: None,
            light,
            medium: PlaceMedium::Land,
            cell: None,
            hide_spots: None,
            cover: None,
            area_m2: None,
            parent: None,
            address: None,
            tags: Vec::new(),
            sky_light: None,
            biome: None,
            sight_path_m: None,
        }
    }

    /// room - hall - street - shop, 300 m each.
    fn town(site: SiteId) -> PlaceGraph {
        let link = |a: PlaceId, b: PlaceId, kind: LinkKind| Link {
            a,
            b,
            kind,
            length_m: Some(300.0),
            door_id: None,
        };
        PlaceGraph {
            seed: crate::fixtures::SEED,
            settlement: site,
            places: vec![
                spot(ROOM, PlaceKind::Room, Light::Indoor),
                spot(HALL, PlaceKind::Hall, Light::Indoor),
                spot(STREET, PlaceKind::Street, Light::Outdoor),
                spot(SHOP, PlaceKind::Shop, Light::Indoor),
            ],
            links: vec![
                link(ROOM, HALL, LinkKind::Door),
                link(HALL, STREET, LinkKind::Door),
                link(STREET, SHOP, LinkKind::Street),
            ],
            doors: Vec::new(),
            home: None,
            work: None,
        }
    }

    /// REQ-SPACE-2, REQ-WORLD-5: a label is a key, else a display name, else an address; a label that is no
    /// address does not match the places without one.
    #[test]
    fn a_label_is_a_key_a_name_or_an_address() {
        let (st, _) = crate::fixtures::world();
        let or = WorldOracles::bare();
        let mut g = town(SiteId {
            cell: CellId(1),
            nth: 0,
        });
        let flat = Address {
            street: 3,
            house: 17,
            flat: Some(80),
        };
        g.places[0].address = Some(flat);
        g.places[1].address = Some(flat);
        g.places[3].name = Some("Old Mill".into());
        g.places[2].name = Some(g.places[3].key.clone());
        let cx = WorldActionContext::new(&st, &or, Some(&g));
        assert_eq!(
            cx.resolve_label(&g.places[3].key),
            Some(SHOP),
            "a key wins over a name"
        );
        assert_eq!(cx.resolve_label("Old Mill"), Some(SHOP));
        assert_eq!(
            cx.resolve_label("s3.h17.f80"),
            Some(ROOM.min(HALL)),
            "ties by id"
        );
        for none in [
            "s3.h17",
            "s3.h17.f8",
            "castle",
            "",
            "s3.h17.",
            "s3.h17.80",
            "s03.h17.f80",
            "s3.h17.f80.r1",
            "bld.s3.h17.f80",
        ] {
            assert_eq!(cx.resolve_label(none), None, "{none:?}");
        }
    }

    /// DECISIONS 61: every room of a dwelling has its address, and the address leads to the entry even when
    /// a room has a lower id; the address of the building leads to its stairs.
    #[test]
    fn an_address_leads_to_the_entry_of_the_dwelling() {
        let (st, _) = crate::fixtures::world();
        let or = WorldOracles::bare();
        let mut g = town(SiteId {
            cell: CellId(1),
            nth: 0,
        });
        let flat = Address {
            street: 3,
            house: 7,
            flat: Some(1),
        };
        // room 1 -> hall 2 -> stairs 3
        g.places[0].address = Some(flat);
        g.places[0].parent = Some(HALL);
        g.places[1].address = Some(flat);
        g.places[1].parent = Some(STREET);
        g.places[2].kind = PlaceKind::Stairs;
        g.places[2].light = Light::Indoor;
        g.places[2].address = Some(flat.building());
        let cx = WorldActionContext::new(&st, &or, Some(&g));
        assert_eq!(
            cx.resolve_label("s3.h7.f1"),
            Some(HALL),
            "the entry, not the room with the lowest id"
        );
        assert_eq!(
            cx.resolve_label("s3.h7"),
            Some(STREET),
            "the stairs of the building"
        );
        assert_eq!(cx.resolve_label("s3.h7.f2"), None);
    }

    /// A way of 0 m is still a move: the least minute for who can walk, no path for who cannot.
    #[test]
    fn a_way_of_no_length_takes_the_least_minute_and_a_walker() {
        let (mut st, _) = crate::fixtures::world();
        let site = SiteId {
            cell: CellId(1),
            nth: 0,
        };
        st.add_site(SiteState::new(site, 50.0, 10.0, st.now, 1440));
        let mut or = WorldOracles::bare();
        or.weather = Some(Arc::new(Still {
            air_c: 10.0,
            snow_mm_h: 0.0,
        }));
        let mut init = PersonInit::new("hook.door", site);
        init.age = Some(30.0);
        let (me, _) = st.add_person(&or, init).expect("person");
        st.whereabouts
            .place(ActorId::Person(me), STREET, None, None)
            .expect("placed");
        let mut g = town(site);
        g.links
            .iter_mut()
            .filter(|l| (l.a, l.b) == (STREET, SHOP))
            .for_each(|l| l.length_m = Some(0.0));
        let now = st.now;
        let ask = |st: &WorldState| {
            let cx = WorldActionContext::new(st, &or, Some(&g));
            let arrive = cx
                .start_move(me, &MoveTarget::Place(SHOP), None, now)
                .map(|e| match e {
                    Effect::Transit { transit, .. } => transit.arrive,
                    e => panic!("not a transit: {e:?}"),
                });
            (cx.travel_minutes(me, STREET, SHOP, now), arrive)
        };
        assert_eq!(
            ask(&st),
            (Some(1.0), Ok(now.saturating_add(Span::minutes(1))))
        );
        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .vit
            .loc_cause = Some(LocCause::Shock);
        assert_eq!(ask(&st), (None, Err(HookRefusal::NoPath)));
    }

    /// The hook and the settlement roads of we-sim give one answer for one road: in dry weather, in
    /// snow and for a body that cannot walk, which gets no transit at some default speed.
    #[test]
    fn a_world_move_takes_the_road_minutes_of_the_settlement() {
        let (mut st, _) = crate::fixtures::world();
        let site = SiteId {
            cell: CellId(1),
            nth: 0,
        };
        st.add_site(SiteState::new(site, 50.0, 10.0, st.now, 1440));
        let mut or = WorldOracles::bare();
        let mut init = PersonInit::new("hook.pace", site);
        init.age = Some(30.0);
        let (me, _) = st.add_person(&or, init).expect("person");
        st.whereabouts
            .place(ActorId::Person(me), ROOM, None, None)
            .expect("placed");
        let g = town(site);
        or.roads = Some(Arc::new(GraphRoads {
            graphs: [(site, g.clone())].into_iter().collect(),
            opts: PathOpts::default(),
        }));
        let now = st.now;
        // (the whole way, the indoor link, the arrival of a move over the whole way)
        let ask = |st: &WorldState, or: &WorldOracles| {
            let cx = WorldActionContext::new(st, or, Some(&g));
            for (a, b) in [
                (ROOM, SHOP),
                (SHOP, ROOM),
                (ROOM, HALL),
                (HALL, STREET),
                (SHOP, SHOP),
            ] {
                assert_eq!(
                    cx.travel_minutes(me, a, b, now),
                    or.road_minutes(st, me, a, b, now),
                    "{a:?} -> {b:?}"
                );
            }
            let arrive = cx
                .start_move(me, &MoveTarget::Place(SHOP), None, now)
                .map(|e| match e {
                    Effect::Transit { transit, .. } => transit.arrive,
                    e => panic!("not a transit: {e:?}"),
                });
            (
                cx.travel_minutes(me, ROOM, SHOP, now),
                cx.travel_minutes(me, ROOM, HALL, now),
                arrive,
            )
        };

        or.weather = Some(Arc::new(Still {
            air_c: 10.0,
            snow_mm_h: 0.0,
        }));
        let (dry, dry_in, _) = ask(&st, &or);
        or.weather = Some(Arc::new(Still {
            air_c: -10.0,
            snow_mm_h: 2.0,
        }));
        let (snow, snow_in, arrive) = ask(&st, &or);
        let (dry, snow) = (dry.expect("a dry road"), snow.expect("a snowy road"));
        assert!(snow > dry, "snow {snow} vs dry {dry}");
        assert!(dry_in.is_some());
        assert_eq!(snow_in, dry_in, "no snow inside");
        assert_eq!(
            arrive,
            Ok(now.saturating_add(Span::minutes(snow.ceil() as i64)))
        );

        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .vit
            .loc_cause = Some(LocCause::Shock);
        assert_eq!(
            ask(&st, &or),
            (None, None, Err(HookRefusal::NoPath)),
            "unconscious"
        );
        st.people.get_mut(me).expect("me").body = None;
        assert_eq!(
            ask(&st, &or),
            (None, None, Err(HookRefusal::NoPath)),
            "no body, no known speed"
        );
    }
}
