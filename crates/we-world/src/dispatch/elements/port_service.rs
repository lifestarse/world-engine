//! Routes element port calls, builds what each actor has around, times heating and walks, burns fires down and applies the changes.

use super::*;
use crate::matter::air::Cell;
use crate::matter::fire::{Burning, Burnt};
use crate::matter::{next_mark, Spot};
use std::collections::VecDeque;
use we_contracts::makeup;
use we_contracts::scales::{ItemKind, ItemSize};
use we_core::time::Span;
use we_sim::vessel;

/// A fire runs in whole pieces of so many minutes on the absolute clock, so days lived one by one and one skip meet the
/// same pieces. Between two marks it shows its last state.
const FIRE_MIN: i64 = 5;
/// The air around a fire is asked for so long at once.
const AIR_AHEAD: Span = Span(3_600_000);
/// How often a fire is run on beforehand, minutes: half of what was run.
const AGAIN_MIN: i64 = 30;
/// The ports that lay fuel.
const LAYS_FUEL: [&str; 3] = ["fire.kindle", "fire.set", "fire.feed"];

/// The rain of a stretch of time, mm/h, falls on a fire: the water it took.
fn rained(fire: &mut Fire, mm_h: f64, cell: &Cell) -> Stuff {
    let long_s = cell.until.since(fire.fuel.aged_to).as_seconds_f64();
    let kg = rain_kg(mm_h, bed_m2(fire), long_s);
    fire.pour(kg, cell.around.kelvin.max(ZERO_CELSIUS_K))
}

/// A fire after a piece of its time. What is given back is what lay on it.
fn burnt_to(fire: &mut Fire, burnt: Burnt, until: Instant) -> impl Iterator<Item = Lump> {
    fire.space = burnt.space;
    fire.watts = burnt.watts.max(0.0);
    let mut pieces = burnt.pieces.into_iter();
    if let Some(fuel) = pieces.next() {
        fire.fuel = fuel;
        fire.restack();
    }
    fire.fuel.aged_to = until;
    pieces
}

impl WorldPorts {
    pub(super) fn serve(&mut self, c: &PortCall) -> Done {
        let v = &self.view(c)?;
        let g = grade(c)?;
        match c.port.as_str() {
            "fire.kindle" | "fire.set" => self.ignite(c, v, g),
            "fire.feed" => self.feed(c, v, g),
            "fire.fan" => self.fan(c, v, g),
            "fire.carry" => self.carry_fire(c, v, g),
            "fire.quench" => self.quench(c, v, g),
            "fire.warm" => self.warm(c, v),
            "fire.heat" => self.heat(c, v, g),
            "fire.dry" | "water.dry" => self.dry(c, v, g),
            "fire.light" => self.light(c, v, g),
            "water.draw" => self.draw(c, v, g),
            "water.carry" => self.carry_water(c, v, g),
            "water.pour" => self.pour(c, v, g),
            "water.dam" | "water.dig" | "water.drain" | "water.break_ice" => self.work(c, v, g),
            "water.wallow" => Ok(self.wallow(c, g)),
            "hazard.shelter" => self.shelter(c, v, g),
            _ => Err(NO_PORT),
        }
    }
}

impl ElementPort for WorldPorts {
    fn serves(&self, port: &str) -> bool {
        key_primitive(port, "").is_some()
    }
    fn call(&mut self, call: &PortCall) -> PortReply {
        match is_key_step(call) {
            Some(true) => self.serve(call).unwrap_or_else(fail),
            Some(false) => PortReply {
                ok: true,
                ..PortReply::default()
            },
            None => fail(NO_PORT),
        }
    }
}

/// The port calls among family effects; `deep`: with those that wait inside a process as well.
pub(in super::super) fn port_calls(effects: &[MatEffect], deep: bool, out: &mut Vec<PortCall>) {
    for e in effects {
        match e {
            MatEffect::Port(c) => out.push(PortCall::clone(c)),
            MatEffect::Process { then, .. } if deep => port_calls(then, true, out),
            _ => {}
        }
    }
}

/// The tags of a world item in the element tables.
pub(super) fn tags_of(it: &Item) -> ElItem {
    ElItem::of(
        TargetRef::Item(it.id),
        it.spec.as_str(),
        Some(it.kind.key()),
        it.mass_kg,
    )
}

/// The water in a world item: that of its matter; of a thing whose matter is not known none unless it is wet, and None
/// when its record does not say how much.
pub(super) fn water_in(it: &Item) -> Option<f64> {
    if let Some(lump) = &it.lump {
        Some(lump.water_kg())
    } else if it.state == ItemState::Wet {
        it.soak
    } else {
        Some(0.0)
    }
}

/// A world item as the ports see it. A broken vessel holds nothing, and what is worn is not burnt.
pub(super) fn port_item(it: &Item) -> PortItem {
    let worn = matches!(
        it.at,
        ItemAt::Person {
            slot: PersonSlot::Worn,
            ..
        }
    );
    let broken = it.state == ItemState::Broken;
    let tags = tags_of(it);
    PortItem {
        spec: it.spec.as_str().to_string(),
        kg: it.mass_kg,
        // What it lay in before is not worked out where the air is unknown: then nobody knows what it is now.
        lump: it.lump.clone().filter(|l| l.past.is_empty()),
        wet: it.state == ItemState::Wet,
        // One litre of water is one kilogram.
        cap_kg: if broken {
            None
        } else {
            we_space::items::capacity_l(it.spec.as_str())
        },
        lit: it.state == ItemState::Lit,
        wet_kg: water_in(it),
        soak_share: soak_share(&tags),
        fuel: !worn && tags.has("fuel"),
        worn,
        broken,
    }
}

/// The effects of a served call that no store of the world holds: the temperature of a dry thing, a light held up, cover taken from a hazard.
pub(super) fn unkept(r: &PortReply) -> BTreeSet<String> {
    let water = r.effects.iter().any(|(_, what, _, _)| what == "water");
    r.effects
        .iter()
        .filter(|(_, what, key, _)| match what.as_str() {
            "fire" | "water" | "body" | "earth" | "shelter" => false,
            "light" => key != "lit",
            "thing" => key != "wet" && !water,
            _ => true,
        })
        .map(|(_, what, key, _)| format!("{what}.{key}"))
        .collect()
}

impl<S: EventStore> Engine<S> {
    /// Burns the fires of the world up to the last mark of their clock before `at`, with all that lies on them, in the
    /// air and the rain of their places. A fire whose rain is not known burns on, and its place is the gap
    /// `world.acts.weather`. What is left of a fire without fuel lies there as ash.
    pub(crate) fn burn_fires(&mut self, at: Instant) {
        let end = Instant::at_minute(at.minute().0.div_euclid(FIRE_MIN) * FIRE_MIN);
        let places: Vec<PlaceId> = self.st.fires.keys().copied().collect();
        for place in places {
            let Some(mut fire) = self.st.fires.remove(&place) else {
                continue;
            };
            self.forget_taken(place, &mut fire);
            if !fire.burning() || fire.fuel.aged_to >= end {
                self.st.fires.insert(place, fire);
                continue;
            }
            self.burn_fire(place, &mut fire, end);
            if fire.burning() || !fire.burnt_down() {
                self.st.fires.insert(place, fire);
            } else {
                self.leave_ash(place, fire.fuel);
            }
        }
    }

    /// What somebody took off a fire burns no more.
    fn forget_taken(&self, place: PlaceId, fire: &mut Fire) {
        let items = &self.st.items;
        fire.laid_on.retain(|i| items.place_of(*i) == Some(place));
    }

    /// Where a fire stands. It stands in the air, also at the water.
    fn fire_spot(&self, place: PlaceId) -> Option<Spot> {
        let (site, indoors) = match we_sim::remains::place_kind(&self.st, place) {
            Some(k) => (k.site, k.indoors),
            None => (open_site(&self.st, place)?, false),
        };
        Some(Spot {
            site,
            indoors,
            room: Some(place),
            bed: Bed::Open,
            wet: false,
        })
    }

    /// Burns one fire up to `end` or until it is out.
    fn burn_fire(&mut self, place: PlaceId, fire: &mut Fire, end: Instant) {
        let Some(spot) = self.fire_spot(place) else {
            self.gap("world.matter.air", format!("no place: a fire at {place:?}"));
            return;
        };
        let mut rain_unknown = false;
        let mut air: VecDeque<Cell> = Default::default();
        while fire.burning() && fire.fuel.aged_to < end {
            let from = fire.fuel.aged_to;
            let until = next_mark(from, FIRE_MIN);
            while air.front().is_some_and(|c| c.until <= from) {
                air.pop_front();
            }
            if air.is_empty() {
                air = match self.around(&spot, from, from + AIR_AHEAD) {
                    Ok(cells) | Err((cells, _)) => cells.into(),
                };
            }
            let Some(around) = air.front().map(|c| c.around.clone()) else {
                self.gap("world.matter.air", format!("{}: unknown", spot.site));
                return;
            };
            let cell = Cell { until, around };
            if !spot.indoors {
                let rain = self.rain_at(spot.site, from.minute().0);
                rain_unknown |= rain.is_none();
                let rain = rain.unwrap_or(0.0);
                let came = rained(fire, rain, &cell);
                self.st.matter_out.came(Sink::Air, &came);
                // Rain that puts out an open flame in a scene does so here.
                if rain >= RAIN_OUT_MM_H {
                    fire.put_out();
                    fire.fuel.aged_to = until;
                    break;
                }
            }
            let was = fire.space.as_ref().map(|s| s.stuff.clone());
            match self.fire_piece(fire, from, cell) {
                Ok((items, burnt)) => {
                    self.keep_burnt(fire, was, items, burnt, from, until);
                }
                Err((code, why)) => {
                    // No law says how it goes on, so it does not go on.
                    self.gap(code, format!("a fire at {place:?}: {why}"));
                    fire.put_out();
                    break;
                }
            }
        }
        if !fire.burning() {
            fire.put_out();
        }
        if rain_unknown {
            self.gap(
                "world.acts.weather",
                format!("{place:?}: the rain on its fire is unknown, taken as none"),
            );
        }
    }

    /// The next hour of each fire, run before it is over: a piece of its time is settled at its end, at once (`burn_fires`).
    /// While all goes as was foreseen it is run on only every `AGAIN_MIN`. `done`: the fires as they stood at the last look.
    pub(crate) fn fires_ahead(&self, done: &mut Fires) -> Vec<crate::ahead::Errand> {
        let burning = self.st.fires.iter().filter(|(_, f)| f.burning());
        let burning: Fires = burning.map(|(p, f)| (*p, f.clone())).collect();
        let was = std::mem::replace(done, burning);
        let new = done.iter().filter(|(p, f)| was.get(p) != Some(f));
        new.filter_map(|(place, fire)| self.fire_errand(*place, fire))
            .collect()
    }

    fn fire_errand(&self, place: PlaceId, fire: &Fire) -> Option<crate::ahead::Errand> {
        let d = self.described.as_ref()?;
        let (book, thing, foreseen) = (d.book.clone(), d.fire.clone()?, d.foreseen.clone());
        let mut fire = fire.clone();
        let mut hour = self.next_hour(&self.fire_spot(place)?, fire.fuel.aged_to);
        let (cell, rain) = hour.pop_front()?;
        rained(&mut fire, rain, &cell);
        let (items, mut next) = self.to_burn(&fire, fire.fuel.aged_to, cell);
        let again = next.from.minute().0.rem_euclid(AGAIN_MIN) == 0;
        if !again && foreseen.knows(&next) {
            return None;
        }
        Some(Box::new(move || loop {
            let Ok(burnt) = foreseen.foresee(&next, &book, &thing) else {
                return;
            };
            drop(burnt_to(&mut fire, burnt, next.cell.until));
            // What lies on it is taken off before long: who knows when.
            let Some((cell, rain)) = hour.pop_front().filter(|_| items.is_empty()) else {
                return;
            };
            if !fire.burning() || rain >= RAIN_OUT_MM_H {
                return;
            }
            rained(&mut fire, rain, &cell);
            next = Burning {
                space: fire.space.clone(),
                pieces: vec![fire.fuel.clone()],
                from: fire.fuel.aged_to,
                cell,
            };
        }))
    }

    /// The pieces of time of a fire in the next hour: the air around it and the rain on it, mm/h.
    fn next_hour(&self, spot: &Spot, from: Instant) -> VecDeque<(Cell, f64)> {
        let air = match self.around(spot, from, from + AIR_AHEAD) {
            Ok(cells) | Err((cells, _)) => cells,
        };
        let mut out = VecDeque::new();
        let mut from = from;
        while let Some(cell) = air.iter().find(|c| c.until > from) {
            let rain = self.rain_at(spot.site, from.minute().0);
            let until = next_mark(from, FIRE_MIN);
            let around = cell.around.clone();
            out.push_back((
                Cell { until, around },
                rain.filter(|_| !spot.indoors).unwrap_or(0.0),
            ));
            from = until;
        }
        out
    }

    /// A fire as the laws are told of it, and the things on it in the order of the pieces after the first, which is the fuel.
    fn to_burn(&self, fire: &Fire, from: Instant, cell: Cell) -> (Vec<ItemId>, Burning) {
        let mut pieces = vec![fire.fuel.clone()];
        let mut items = Vec::with_capacity(fire.laid_on.len());
        for id in &fire.laid_on {
            let lump = self.st.items.get(*id).and_then(|it| it.lump.as_ref());
            if let Some(lump) = lump.filter(|l| l.past.is_empty()) {
                items.push(*id);
                pieces.push(lump.clone());
            }
        }
        let space = fire.space.clone();
        let burning = Burning {
            space,
            pieces,
            from,
            cell,
        };
        (items, burning)
    }

    /// Runs the fuel and what lies on it through one row of air, without changing anything.
    fn fire_piece(
        &self,
        fire: &Fire,
        from: Instant,
        cell: Cell,
    ) -> Result<(Vec<ItemId>, Burnt), (&'static str, String)> {
        let laws = self.described.as_ref();
        let laws = laws.and_then(|d| Some((d, d.fire.as_ref()?)));
        let (d, thing) = laws.ok_or((
            "world.matter.no_book",
            "no laws of fire are described".to_string(),
        ))?;
        let (items, next) = self.to_burn(fire, from, cell);
        let burnt = d.foreseen.burnt(&next, &d.book, thing);
        burnt
            .map(|burnt| (items, burnt))
            .map_err(|e| ("world.matter.halted", e))
    }

    /// Stores what one piece of time made of a fire and of what lies on it. The gas in its space is counted as air: what
    /// left the lumps is what the outside gained and what the space holds more than before (`was`).
    fn keep_burnt(
        &mut self,
        fire: &mut Fire,
        was: Option<Stuff>,
        items: Vec<ItemId>,
        burnt: Burnt,
        from: Instant,
        until: Instant,
    ) {
        let book = &mut self.st.matter_out;
        book.out(Sink::Air, &burnt.gained);
        if let Some(space) = &burnt.space {
            book.out(Sink::Air, &space.stuff);
        }
        if let Some(was) = &was {
            book.came(Sink::Air, was);
        }
        let pieces = burnt_to(fire, burnt, until);
        for (id, mut lump) in items.into_iter().zip(pieces) {
            // Where older air is unknown the stamp stays, and that time is made up later.
            if lump.aged_to >= from {
                lump.aged_to = lump.aged_to.max(until);
            }
            let left_kg = lump.kg();
            if let Some(it) = self.st.items.get_mut(id) {
                it.set_lump(lump);
            }
            if !(left_kg > MASS_EPS_KG) {
                self.st.use_up(id, None, Sink::Ground);
                fire.laid_on.retain(|i| *i != id);
            }
        }
    }

    /// What is left of the fuel lies at the place as ash, with the ash that is there.
    fn leave_ash(&mut self, place: PlaceId, mut left: Lump) {
        let spec = SpecKey::new(ASH).ok();
        let Some(spec) = spec.filter(|_| left.kg() > MASS_EPS_KG) else {
            self.st.to_ground(Some(place), &left.stuff);
            return;
        };
        left.alight = 0.0;
        left.marks.clear();
        left.was = None;
        let here = self.st.items.at_place(place);
        let old = here.iter().find(|it| {
            it.spec == spec && !it.hidden && it.lump.as_ref().is_some_and(|l| l.bed == Bed::Open)
        });
        let old = old.map(|it| it.id);
        if let Some(id) = old {
            self.bring_item(id, left.aged_to);
            let lying = self.st.items.get(id).and_then(|it| it.lump.clone());
            if let Some(mut lump) = lying.filter(|l| l.past.is_empty()) {
                let stamp = lump.aged_to.max(left.aged_to);
                lump.aged_to = stamp;
                left.aged_to = stamp;
                lump.join(left);
                lump.shape_as(ASH);
                if let Some(it) = self.st.items.get_mut(id) {
                    it.set_lump(lump);
                }
                return;
            }
        }
        left.shape_as(ASH);
        let at = ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: place,
            pos: None,
        };
        let id = self.st.items.create(
            &mut self.st.ids,
            ItemKind::Misc,
            spec,
            left.kg(),
            ItemSize::Small,
            at,
            None,
        );
        if let Some(it) = self.st.items.get_mut(id) {
            it.set_lump(left);
        }
    }

    /// Lays a thing on the fire or the stack of its place: from now on it burns with it. False: there is no stack, the
    /// thing does not lie there, or nobody knows what it is made of (the gap `world.fire.no_matter`).
    pub(crate) fn lay_on(&mut self, place: PlaceId, item: ItemId) -> bool {
        let Some(fire) = self.st.fires.get(&place) else {
            return false;
        };
        if fire.laid_on.contains(&item) {
            return true;
        }
        // It lay elsewhere up to the instant the fire stands at.
        let at = if fire.burning() {
            fire.fuel.aged_to
        } else {
            self.st.now
        };
        self.bring_item(item, at);
        if self.st.items.place_of(item) != Some(place) {
            return false;
        }
        let Some(it) = self.st.items.get(item) else {
            return false;
        };
        if it.lump.is_none() {
            let spec = it.spec.as_str().to_string();
            self.gap("world.fire.no_matter", spec);
            return false;
        }
        if let Some(fire) = self.st.fires.get_mut(&place) {
            fire.laid_on.push(item);
        }
        true
    }

    /// The fire or the stack of a place as who stands by sees it.
    pub(crate) fn fire_seen(&self, place: PlaceId) -> Option<FireSeen> {
        let f = self.st.fires.get(&place)?;
        Some(FireSeen {
            signs: vec![f.sign()],
            what: f.what.clone(),
            kg: f.fuel.kg(),
        })
    }

    /// Brings the stacks that do not burn at these places to `at`, with what lies on them: a stack dries and rots as any
    /// thing does, and is brought to now when somebody deals with it.
    fn bring_stacks(&mut self, places: &BTreeSet<PlaceId>, at: Instant) {
        for place in places {
            let fires = &mut self.st.fires;
            let Some(mut fire) = fires.remove(place) else {
                continue;
            };
            if !fire.burning() {
                self.forget_taken(*place, &mut fire);
                for id in &fire.laid_on {
                    self.bring_item(*id, at);
                }
                if fire.fuel.aged_to < at {
                    let spot = self.fire_spot(*place);
                    if let Some(next) = self.bring_lump(&fire.fuel, spot, at, "a laid stack") {
                        fire.fuel = next;
                        fire.restack();
                    }
                }
                if !(fire.fuel.kg() > MASS_EPS_KG) {
                    self.st.to_ground(Some(*place), &fire.fuel.stuff);
                    continue;
                }
            }
            self.st.fires.insert(*place, fire);
        }
    }

    /// A fire that was lit just now has run through no piece of its time yet: its heat is what the laws say of the next
    /// one. Nothing else is taken from that run.
    fn first_heats(&mut self) {
        let new: Vec<PlaceId> = self
            .st
            .fires
            .iter()
            .filter(|(_, f)| f.burning() && !(f.watts > 0.0))
            .map(|(place, _)| *place)
            .collect();
        for place in new {
            let Some(spot) = self.fire_spot(place) else {
                continue;
            };
            let Some(fire) = self.st.fires.get(&place) else {
                continue;
            };
            let from = fire.fuel.aged_to;
            let until = from + Span::minutes(FIRE_MIN);
            let cells = match self.around(&spot, from, until) {
                Ok(cells) | Err((cells, _)) => cells,
            };
            // The first row is enough for a guess of a few minutes.
            let Some(around) = cells.into_iter().next().map(|c| c.around) else {
                continue;
            };
            let run = self.fire_piece(fire, from, Cell { until, around });
            // A fire that no law can run is told when it burns (`burn_fire`).
            if let Ok((_, burnt)) = run {
                if let Some(f) = self.st.fires.get_mut(&place) {
                    f.watts = burnt.watts.max(0.0);
                }
            }
        }
    }

    /// Takes back what was laid in a fire from a thing that cannot give it.
    fn unlay(&mut self, place: PlaceId, laid: &Stuff) {
        let fires = &mut self.st.fires;
        let taken = fires
            .get_mut(&place)
            .is_some_and(|f| take_rows(&mut f.fuel, laid));
        if taken {
            if let Some(f) = fires.get_mut(&place) {
                if !f.fuel.stuff.is_empty() {
                    f.restack();
                }
            }
            fires::settle(&mut self.st.fires);
        } else {
            // Some of it was carried on already. The books say that it came from what was used up.
            self.st.matter_out.came(Sink::Used, laid);
        }
    }

    /// Rain on the open ground of a site, mm/h, without the snow (it puts no fire out); None with the
    /// weather unknown.
    pub(super) fn rain_at(&self, site: SiteId, minute: i64) -> Option<f64> {
        let s = self.st.sites.get(site)?;
        let w = self
            .or
            .weather
            .as_ref()?
            .at(s.lat, s.lon, Instant::at_minute(minute))?;
        Some(we_sim::sky::rain_and_snow(&w).0)
    }

    /// The ports for the calls of one routing pass, over the store burnt up to `at` and the works of the
    /// world; both go back with `settle_elements`. None: nothing is called. An actor whose surroundings at a
    /// place are unknown has no view there: the reason is a gap and his calls from there fail with `no_env`.
    pub(in super::super) fn element_ports(
        &mut self,
        calls: &[PortCall],
        at: Instant,
    ) -> Option<WorldPorts> {
        if calls.is_empty() {
            return None;
        }
        self.burn_fires(at);
        let mut stacks = BTreeSet::new();
        for c in calls {
            stacks.extend(
                view_key(c)
                    .1
                    .or_else(|| we_sim::agents::actor_at(&self.st, c.actor, at)),
            );
            stacks.extend(c.roles.values().filter_map(|t| match t {
                TargetRef::Place(p) => Some(*p),
                _ => None,
            }));
        }
        self.bring_stacks(&stacks, at);
        let mut views = BTreeMap::new();
        for key in calls.iter().map(view_key).collect::<BTreeSet<ViewKey>>() {
            let own: Vec<&PortCall> = calls.iter().filter(|c| view_key(c) == key).collect();
            match self.port_view(key, &own, at) {
                Ok(v) => {
                    views.insert(key, v);
                }
                Err(why) => self.gap("world.acts.port", why),
            }
        }
        Some(WorldPorts {
            store: ElementStore::of(&self.st, views.values().flat_map(|v| v.items.keys())),
            fires: std::mem::take(&mut self.st.fires),
            features: std::mem::take(&mut self.link.features),
            views,
            minute: at.minute().0,
            changes: Vec::new(),
        })
    }

    /// Seconds an act that heats takes (s12 3.5.2: its port decides): what the port answers for the whole work
    /// when the call is tried on a copy of the store, so the length of the act, its process and the minute its
    /// heat lands are those of the port. None: the act does not heat, is refused, has nothing to heat, or the
    /// port cannot do it now; the act then has the handling time of its class, and the call itself says why.
    pub(in super::super) fn heating_time(
        &mut self,
        frame: &ElFrame,
        facts: &ElFacts,
        at: Instant,
    ) -> Option<f64> {
        let ruling = judge(frame, facts)
            .ok()
            .filter(|r| r.port.as_deref() == Some("fire.heat"))?;
        let calls = outcome(frame, &ruling, None, facts).ok()?.port_calls;
        let key = view_key(calls.first()?);
        let view = self
            .port_view(key, &calls.iter().collect::<Vec<_>>(), at)
            .ok()?;
        let store = ElementStore::of(&self.st, view.items.keys());
        // Heating reads no works.
        let mut trial = WorldPorts {
            store,
            fires: self.st.fires.clone(),
            features: BTreeMap::new(),
            views: BTreeMap::from([(key, view)]),
            minute: at.minute().0,
            changes: Vec::new(),
        };
        calls
            .iter()
            .filter_map(|c| trial.call(c).seconds)
            .find(|s| *s > 0.0)
    }

    /// Who begins to warm himself gets the heat of the fire from now on, for as long as the act takes. In a scene the
    /// flames there warm him by where he stands.
    pub(in super::super) fn sit_by_fire(&mut self, calls: &[PortCall], seconds: f64, at: Instant) {
        for c in calls.iter().filter(|c| c.port == "fire.warm") {
            let Some(who) = c.actor.person() else {
                continue;
            };
            let there = place_role(c, &["source", "destination"]).or(view_key(c).1);
            let Some(place) = there.or_else(|| self.here_now(who)) else {
                continue;
            };
            let daily = self
                .st
                .people
                .get(who)
                .is_some_and(|p| p.scene_held.is_none());
            if daily && !we_sim::air::warm_up(&mut self.st, &self.or, who, place, at, seconds) {
                self.gap("world.acts.port", format!("{}:{}:{NO_FIRE}", c.cls, c.port));
            }
        }
    }

    /// Seconds of the walk an act makes to another place of the site (s12 3.5.2, the work "move": its port
    /// decides): the shortest way through the place graph at the walking speed of the actor. Err: there is no
    /// way, or its length or the speed is not known; no time is made up.
    pub(in super::super) fn walk_s(
        &self,
        site: SiteId,
        from: PlaceId,
        to: PlaceId,
        speed_m_s: Option<f64>,
    ) -> Result<f64, &'static str> {
        let graph = &self
            .graphs
            .get(&site)
            .ok_or("the site has no place graph")?
            .graph;
        let way = route(graph, from, to, &PathOpts::default());
        let metres = way
            .metres
            .filter(|_| way.ok)
            .ok_or("there is no way to the place named")?;
        if way.unknown > 0 {
            return Err("the length of the way to the place named is not known");
        }
        let speed = speed_m_s
            .filter(|v| v.is_finite() && *v > 0.0)
            .ok_or("the walking speed of the actor is not known")?;
        Ok(metres / speed)
    }

    /// What a person has around where the act was done (where he is now, when the calls carry no place):
    /// the air there, the things on him, and the things lying there that a call names. A vessel he carried
    /// away is by now where he brought it.
    pub(super) fn port_view(
        &mut self,
        (a, done_at): ViewKey,
        calls: &[&PortCall],
        at: Instant,
    ) -> Result<PortView, String> {
        let person = a.person().ok_or("the actor is not a person")?;
        let site = self
            .st
            .people
            .get(person)
            .ok_or("the actor is not a person of the world")?
            .core
            .site;
        let place = done_at.or_else(|| we_sim::agents::where_at(&self.st, person, at));
        let indoors = place.is_some_and(|p| self.graphs.get(&site).is_some_and(|g| g.indoors(p)));
        let (air_c, rh_pct) = self.place_air(site, place, indoors)?;
        let outside = we_sim::sky::outside_weather(&self.st, &self.or, site, at)
            .ok_or("the weather is unknown")?;
        let in_water = self.place_is_water(person, place);
        let near = place
            .and_then(|p| self.graphs.get(&site)?.place(p))
            .and_then(|pl| water_near(pl, in_water))
            .filter(|w| self.source_runs(site, w, at));
        let water_c = match near.as_deref() {
            // The weather history gives the temperature of the water at the surface, not of ground water.
            None | Some("well" | "spring") => None,
            Some(_) => self.source_water_c(site, at),
        };
        let air = self
            .st
            .sites
            .get(site)
            .and_then(|s| self.or.place(&self.st, s.lat, s.lon, at))
            .ok_or("the air pressure is unknown")?;
        // Fuel goes into a fire as the matter it is now.
        if calls.iter().any(|c| LAYS_FUEL.contains(&c.port.as_str())) {
            let named = calls.iter().flat_map(|c| c.roles.values());
            let named = named.filter_map(|t| match t {
                TargetRef::Item(id) => Some(*id),
                _ => None,
            });
            let held = self.st.items.on(a).into_iter().map(|it| it.id);
            let mut fuel: BTreeSet<ItemId> = named.chain(held).collect();
            fuel.retain(|id| {
                let it = self.st.items.get(*id);
                it.is_some_and(|it| it.lump.is_some() && tags_of(it).has("fuel"))
            });
            for id in fuel {
                self.bring_item(id, at);
            }
        }
        let mut items: BTreeMap<ItemId, PortItem> = self
            .st
            .items
            .on(a)
            .into_iter()
            .map(|it| (it.id, port_item(it)))
            .collect();
        for c in calls {
            let to = c
                .roles
                .get("destination")
                .filter(|_| c.port == "water.carry");
            // A thing in a container is at hand where the container is.
            let at_hand = |it: &&Item| match self.st.items.root(&it.at) {
                Some(ItemAt::Place { holder, .. }) => {
                    Some(*holder) == place || to == Some(&TargetRef::Place(*holder))
                }
                Some(ItemAt::Person { holder, .. }) => {
                    *holder == a || to == Some(&TargetRef::Actor(*holder))
                }
                None | Some(ItemAt::In { .. }) => false,
            };
            for t in c.roles.values() {
                let TargetRef::Item(id) = t else { continue };
                if let Some(it) = self.st.items.get(*id).filter(at_hand) {
                    items.insert(*id, port_item(it));
                }
            }
        }
        Ok(PortView {
            place,
            indoors,
            air_c,
            humidity: rh_pct / 100.0,
            rain_mm_h: we_sim::sky::rain_and_snow(&outside).0,
            boil_c: we_planet::atmosphere::boiling_k(air.pressure_bar) - 273.15,
            water_c,
            water_source: near.is_some(),
            house_burns: calls.iter().any(|c| c.port == "fire.set")
                && place.is_some_and(|p| {
                    we_sim::hazards::can_burn_house(&self.st, &self.or, site, p, at).is_ok()
                }),
            items,
        })
    }

    /// Takes the store and the works back from the ports, applies what the calls did to the things and bodies
    /// of the world, and records as gaps the calls that failed (`class:port:reason`) and what no store holds. A
    /// change of a thing that is gone by now is the gap `world.acts.late`, as for every other row.
    pub(in super::super) fn settle_elements(
        &mut self,
        ports: WorldPorts,
        replies: &[(PortCall, PortReply)],
        at: Instant,
    ) {
        self.st.fires = ports.fires;
        self.link.features = ports.features;
        for flow in &ports.store.flows {
            self.water_flows(flow);
        }
        for c in &ports.changes {
            if let Err((what, why)) = self.apply_element(c, at) {
                let code = if why == GONE {
                    "world.acts.late"
                } else {
                    "world.acts.element"
                };
                self.gap(code, format!("{what}: {why}"));
            }
        }
        self.first_heats();
        for (call, r) in replies {
            let id = format!("{}:{}", call.cls, call.port);
            if !r.ok {
                self.gap(
                    "world.acts.port",
                    format!("{id}:{}", r.reason.as_deref().unwrap_or("no reason")),
                );
            }
            for what in unkept(r) {
                self.gap("world.acts.element", format!("{id}: no store for {what}"));
            }
        }
    }

    /// Does to the water of the vessels what a call did to it. What was poured on something is booked as come from the
    /// water where it went, so it goes out to the water here.
    fn water_flows(&mut self, flow: &Flow) {
        let st = &mut self.st;
        match *flow {
            Flow::In { into, water: w } => {
                vessel::pour_in(st, into, w.kg, w.temp_c, w.boiled);
            }
            Flow::Out { from, kg } => {
                vessel::take_water(st, from, kg, Sink::Water);
            }
            Flow::Over { from, into, kg } => {
                vessel::pour_over(st, from, into, kg);
            }
            Flow::Heated {
                item,
                temp_c,
                boiled,
                steam_kg,
            } => vessel::heat_water(st, item, temp_c, boiled, steam_kg),
        }
    }

    pub(super) fn apply_element(
        &mut self,
        c: &ElementChange,
        at: Instant,
    ) -> Result<(), (&'static str, &'static str)> {
        match c {
            ElementChange::FuelUsed {
                item,
                place,
                laid,
                left,
            } => {
                let lump = self.st.items.get(*item).map(|it| it.lump.clone());
                let mut lump = match lump {
                    Some(Some(lump)) => lump,
                    other => {
                        self.unlay(*place, laid);
                        let why = if other.is_none() { GONE } else { OTHER_MATTER };
                        return Err(("fuel_used", why));
                    }
                };
                if !take_rows(&mut lump, laid) {
                    self.unlay(*place, laid);
                    return Err(("fuel_used", OTHER_MATTER));
                }
                if let Some(shape) = left {
                    lump.shape = *shape;
                }
                let left_kg = lump.kg();
                if let Some(it) = self.st.items.get_mut(*item) {
                    it.set_lump(lump);
                }
                if !(left_kg > MASS_EPS_KG) {
                    self.st.use_up(*item, None, Sink::Ground);
                }
                Ok(())
            }
            ElementChange::HouseSet { place, by } => {
                let of = |p| self.st.people.get(p).map(|x| x.core.site);
                let site = by.person().and_then(of).ok_or(("house_set", GONE))?;
                let burn = we_sim::hazards::RoomBurn::set(*place, at);
                let rows = we_sim::hazards::room_burns_now(&mut self.st, &self.or, site, &burn);
                self.log_sim_at(rows);
                Ok(())
            }
            ElementChange::Poured(stuff) => {
                self.st.matter_out.came(Sink::Water, stuff);
                Ok(())
            }
            ElementChange::Dropped { place, stuff } => {
                self.st.to_ground(Some(*place), stuff);
                Ok(())
            }
            ElementChange::Earth { place, kind, m3 } => {
                self.earth_moved(*place, kind, *m3);
                Ok(())
            }
            ElementChange::Melted { item, kg } => self
                .st
                .use_up(*item, Some(*kg), we_contracts::lump::Sink::Water)
                .then_some(())
                .ok_or(("melted", GONE)),
            ElementChange::Lit { item, on: true } => self
                .element_state(
                    *item,
                    &[ItemState::Whole, ItemState::Lit],
                    ItemState::Lit,
                    at,
                )
                .map_err(|e| ("lit", e)),
            ElementChange::Lit { item, on: false } => {
                match self.st.items.get(*item).map(|it| it.state) {
                    None => Err(("put_out", GONE)),
                    Some(ItemState::Lit) => self
                        .element_state(*item, &[ItemState::Lit], ItemState::Whole, at)
                        .map_err(|e| ("put_out", e)),
                    // The water that put it out has made it wet already.
                    Some(_) => Ok(()),
                }
            }
            ElementChange::Wet { item, soak_kg } => {
                self.bring_item(*item, at);
                let it = self.st.items.get(*item).ok_or(("wet", GONE))?;
                let had = water_in(it);
                let own = it.lump.as_ref().map_or(0.0, Lump::water_kg);
                let hold_kg = soak_share(&tags_of(it)) * (it.mass_kg - own);
                let wet_kg = soaked(had, hold_kg, *soak_kg);
                self.element_state(
                    *item,
                    &[ItemState::Whole, ItemState::Lit, ItemState::Wet],
                    ItemState::Wet,
                    at,
                )
                .map_err(|e| ("wet", e))?;
                if let Some(it) = self
                    .st
                    .items
                    .get_mut(*item)
                    .filter(|it| it.state == ItemState::Wet)
                {
                    if let Some(mut lump) = it.lump.clone() {
                        let more = wet_kg.unwrap_or(0.0) - had.unwrap_or(0.0);
                        let came = wet_lump(&mut lump, more);
                        it.soak = None;
                        it.set_lump(lump);
                        self.st.matter_out.came(Sink::Water, &came);
                    } else {
                        it.soak = wet_kg;
                    }
                }
                Ok(())
            }
            ElementChange::Dried { item, kg } => {
                self.bring_item(*item, at);
                let it = self.st.items.get(*item).ok_or(("dried", GONE))?;
                if let Some(mut lump) = it.lump.clone() {
                    let went = dry_lump(&mut lump, *kg);
                    // It is called wet while it holds more than a thing of its kind does.
                    let row = makeup::of(it.spec.as_str());
                    let own = row.and_then(|r| r.of.get(WATER)).copied().unwrap_or(0.0);
                    let wet = it.state == ItemState::Wet;
                    let dry = lump.water_kg() <= own * lump.kg() + DRY_KG;
                    self.st.matter_out.out(Sink::Air, &went);
                    if let Some(it) = self.st.items.get_mut(*item) {
                        it.set_lump(lump);
                    }
                    if !(wet && dry) {
                        return Ok(());
                    }
                    return self
                        .element_state(*item, &[ItemState::Wet], ItemState::Whole, at)
                        .map_err(|e| ("dried", e));
                }
                if it.state != ItemState::Wet {
                    return Err(("dried", OTHER_STATE));
                }
                let left = it.soak.ok_or(("dried", NO_SOAK))? - kg;
                if left > DRY_KG {
                    if let Some(it) = self.st.items.get_mut(*item) {
                        it.soak = Some(left);
                    }
                    return Ok(());
                }
                // The effect ends the known amount of water with the state.
                self.element_state(*item, &[ItemState::Wet], ItemState::Whole, at)
                    .map_err(|e| ("dried", e))
            }
            ElementChange::WetBody { who, kg } => {
                let c = self.clothes_of(*who).ok_or(("wet_body", NO_BODY))?;
                c.water_kg = (c.water_kg + kg).min(c.hold_kg);
                Ok(())
            }
            ElementChange::SoakBody { who } => {
                we_body::thermal::soak(self.clothes_of(*who).ok_or(("soak_body", NO_BODY))?);
                Ok(())
            }
            ElementChange::DriedBody { who, kg } => {
                let c = self.clothes_of(*who).ok_or(("dried_body", NO_BODY))?;
                c.water_kg = (c.water_kg - kg).max(0.0);
                Ok(())
            }
            ElementChange::BuiltIn { item, place } => {
                let it = self.st.items.get(*item).ok_or(("built_in", GONE))?;
                // The sheet of a half-built shelter lies there already.
                if !matches!(&it.at, ItemAt::Place { holder, .. } if holder == place) {
                    let to = ItemAt::Place {
                        slot: PlaceSlot::Place,
                        holder: *place,
                        pos: None,
                    };
                    self.apply_one(Effect::ItemMoved { item: *item, to }, at);
                }
                Ok(())
            }
        }
    }

    /// Sets the state of a thing that is now in one of the states `from`. A state the world refuses is a
    /// gap of `apply_one`.
    pub(super) fn element_state(
        &mut self,
        item: ItemId,
        from: &[ItemState],
        to: ItemState,
        at: Instant,
    ) -> Result<(), &'static str> {
        let now = self.st.items.get(item).ok_or(GONE)?.state;
        if !from.contains(&now) {
            return Err(OTHER_STATE);
        }
        if now != to {
            self.apply_one(
                Effect::ItemState {
                    item,
                    from: Some(now),
                    to,
                },
                at,
            );
        }
        Ok(())
    }

    pub(super) fn clothes_of(&mut self, who: ActorId) -> Option<&mut Clothing> {
        let body = self.st.people.get_mut(who.person()?)?.body.as_mut()?;
        Some(&mut body.clothing)
    }
}
