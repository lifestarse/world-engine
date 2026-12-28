//! Routes element port calls, builds what each actor has around, times heating and walks, burns fires down and applies the changes.

use super::*;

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
            "fire.warm" => self.warm(c, v, g),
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

/// The water in a world item: none unless it is wet; None: it is wet and its record does not say how much.
pub(super) fn water_in(it: &Item) -> Option<f64> {
    if it.state == ItemState::Wet {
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

/// The kind of matter that no fire burns.
const ASH: &str = "bone_mineral";

/// The effects of a served call that no store of the world holds: heat on a body, the temperature of a
/// dry thing, a light held up, cover taken from a hazard.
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
    /// Burns the fires that acts lit down to `at`, under the rain of their places. A fire whose rain is
    /// not known burns on, and its place is the gap `world.acts.weather`.
    pub(in super::super) fn burn_elements(&mut self, at: Instant) {
        let mut store = std::mem::take(&mut self.acts_ext.elements);
        let mut unknown = BTreeSet::new();
        // A fire can outlive the people of its site, and the place graphs with them: the site comes from the
        // saved state, so a reopened world burns its fires as the one that ran on.
        let mut sites = BTreeMap::new();
        store.burn_to(at.minute().0, &mut |place, minute| {
            let rain = match *sites
                .entry(place)
                .or_insert_with(|| open_site(&self.st, place))
            {
                Some(site) => self.rain_at(site, minute),
                // Every place of a site that is not an open one is under a roof.
                None => Some(0.0),
            };
            if rain.is_none() {
                unknown.insert(place);
            }
            rain
        });
        self.acts_ext.elements = store;
        self.book_ash();
        for place in unknown {
            self.gap(
                "world.acts.weather",
                format!("{place:?}: the rain on its fire is unknown, taken as none"),
            );
        }
    }

    /// Books what the fires have burnt: what can burn and the water went up into the air, the mineral is ash on the
    /// ground.
    fn book_ash(&mut self) {
        for mut spent in std::mem::take(&mut self.acts_ext.elements.spent) {
            let ash: Stuff = spent.remove_entry(ASH).into_iter().collect();
            self.st.matter_out.out(Sink::Ground, &ash);
            self.st.matter_out.out(Sink::Air, &spent);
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

    /// The ports for the calls of one routing pass, over the store burnt down to `at` and the works of the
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
        self.burn_elements(at);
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
            store: std::mem::take(&mut self.acts_ext.elements),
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
        let store = self.acts_ext.elements.clone();
        // Heating reads no works.
        let mut trial = WorldPorts {
            store,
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
        let place = done_at.or_else(|| self.st.whereabouts.place_of(a));
        let indoors = place.is_some_and(|p| self.graphs.get(&site).is_some_and(|g| g.indoors(p)));
        let (air_c, rh_pct) = self.act_air(person, indoors)?;
        let outside = we_sim::sky::outside_weather(&self.st, &self.or, site, at)
            .ok_or("the weather is unknown")?;
        let in_water = self.place_is_water(person, place);
        let near = place
            .and_then(|p| self.graphs.get(&site)?.place(p))
            .and_then(|pl| water_near(pl, in_water));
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
        self.acts_ext.elements = ports.store;
        self.link.features = ports.features;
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
        self.book_ash();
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

    pub(super) fn apply_element(
        &mut self,
        c: &ElementChange,
        at: Instant,
    ) -> Result<(), (&'static str, &'static str)> {
        match c {
            ElementChange::FuelUsed { item, kg, place } => {
                let it = self.st.items.get_mut(*item).ok_or(("fuel_used", GONE))?;
                let left = (it.mass_kg - kg).max(0.0);
                if let Some(s) = it.soak.as_mut() {
                    *s *= left / it.mass_kg;
                }
                // It lies in the fire now and leaves it as it burns.
                let mut laid = it
                    .lump
                    .as_ref()
                    .map(|l| l.stuff.clone())
                    .unwrap_or_default();
                if !self.use_up(*item, Some(*kg), Sink::Air) {
                    return Err(("fuel_used", GONE));
                }
                let left = self.st.items.get(*item).and_then(|it| it.lump.as_ref());
                for (kind, g) in left.into_iter().flat_map(|l| &l.stuff) {
                    if let Some(x) = laid.get_mut(kind) {
                        *x -= *g;
                    }
                }
                if let Some(f) = self.acts_ext.elements.fires.get_mut(place) {
                    self.st.matter_out.came(Sink::Air, &laid);
                    for (kind, g) in laid.into_iter().filter(|(_, g)| *g > Grain::ZERO) {
                        *f.matter.entry(kind).or_default() += g;
                    }
                }
                Ok(())
            }
            ElementChange::Melted { item, kg } => self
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
                let it = self.st.items.get(*item).ok_or(("wet", GONE))?;
                let wet_kg = soaked(
                    water_in(it),
                    soak_share(&tags_of(it)) * it.mass_kg,
                    *soak_kg,
                );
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
                    it.soak = wet_kg;
                }
                Ok(())
            }
            ElementChange::Dried { item, kg } => {
                let it = self.st.items.get(*item).ok_or(("dried", GONE))?;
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
