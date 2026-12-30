//! Port calls that light, feed, fan, carry and quench fires or heat with them, and the view and item changes all calls share.

use super::*;

/// The fuel nobody named: the heaviest piece, so that a letter is not burnt while there is wood.
pub(super) fn heaviest_fuel(v: &PortView) -> Option<(ItemId, &PortItem)> {
    let mut best: Option<(ItemId, &PortItem)> = None;
    for (i, it) in v
        .items
        .iter()
        .filter(|(_, it)| it.fuel && it.kg > 0.0 && it.lump.is_some())
    {
        if best.is_none_or(|(_, b)| it.kg > b.kg) {
            best = Some((*i, it));
        }
    }
    best
}

/// The bed of a fire lies within the reach of a standing person.
pub(super) fn bed_in_reach(area_m2: f64) -> bool {
    let reach = geom::FIST_REACH_M + geom::body_radius_m(geom::DEFAULT_HEIGHT_M);
    area_m2 <= math::PI * reach * reach
}

/// The ground a stack covers, by the bulk of a campfire.
pub(super) fn bed_m2(f: &Fire) -> f64 {
    source_area_m2(&PlaceFire {
        body: FireBody::Source(new_source(
            SourceKind::Campfire,
            f.fuel.dry_kg(),
            100.0 * f.fuel.moisture(),
            f.lit(),
        )),
        at: Xy::default(),
        label: FireLabel::Campfire,
        radius_m: 0.0,
    })
}

/// Water that puts a fire out, kg: none for a small flame; else what drowns the bed or, if that is less,
/// what cools as much as the fire gives while it is held down (the rule of the scenes for a large source).
pub(super) fn quench_kg(f: &Fire, water_c: f64, boil_c: f64) -> f64 {
    let watts = f.power_w();
    if watts <= LinkConfig::default().small_flame_w {
        return 0.0;
    }
    let cooled = watts / water_cooling_at_w(1.0, QUENCH_HOLD_S, water_c, boil_c);
    let area = bed_m2(f);
    if bed_in_reach(area) {
        cooled.min(DROWN_KG_M2 * area)
    } else {
        cooled
    }
}

impl WorldPorts {
    /// The view of a call; numbers that are not finite are facts nobody knows.
    pub(super) fn view(&self, c: &PortCall) -> Result<PortView, &'static str> {
        let v = self.views.get(&view_key(c)).ok_or(NO_ENV)?;
        let known = [v.air_c, v.humidity, v.rain_mm_h, v.boil_c]
            .iter()
            .all(|x| x.is_finite());
        if known {
            Ok(v.clone())
        } else {
            Err(NO_ENV)
        }
    }

    /// One thing in every view that has it.
    pub(super) fn on_item(&mut self, id: ItemId, change: impl Fn(&mut PortItem)) {
        for v in self.views.values_mut() {
            if let Some(it) = v.items.get_mut(&id) {
                change(it);
                if it.kg <= MASS_EPS_KG {
                    v.items.remove(&id);
                }
            }
        }
    }

    pub(super) fn lose_mass(&mut self, id: ItemId, kg: f64) {
        self.on_item(id, |it| {
            let left = (it.kg - kg).max(0.0);
            let stays = if it.kg > 0.0 { left / it.kg } else { 0.0 };
            it.wet_kg = it.wet_kg.map(|w| w * stays);
            if let Some(lump) = &mut it.lump {
                lump.take(1.0 - stays, &BTreeMap::new());
            }
            it.kg = left;
        });
    }

    pub(super) fn set_lit(&mut self, id: ItemId, on: bool) {
        self.on_item(id, |it| it.lit = on);
        self.changes.push(ElementChange::Lit { item: id, on });
    }

    pub(super) fn burning_at(&self, place: PlaceId) -> Result<&Fire, &'static str> {
        self.fires
            .get(&place)
            .filter(|f| f.burning())
            .ok_or(NO_FIRE)
    }

    pub(super) fn fire_reply(&self, place: PlaceId) -> PortReply {
        let f = self.fires.get(&place);
        let state = match f {
            Some(f) if f.lit() => "lit",
            Some(f) if f.smoulder() => "smoulder",
            Some(_) => "laid",
            None => "out",
        };
        let at = TargetRef::Place(place);
        let kg = f.map_or(0.0, |f| f.fuel.kg());
        done(
            state,
            vec![
                eff(&at, "fire", "state", state),
                eff(&at, "fire", "fuel_kg", format!("{kg:.2}")),
            ],
        )
    }

    /// A torch, candle or lamp is lit.
    pub(super) fn light_up(&mut self, id: ItemId, it: &PortItem, g: ElGrade) -> PortReply {
        if share(g) <= 0.0 {
            return spoiled();
        }
        if !it.lit {
            self.set_lit(id, true);
        }
        done(
            "lit",
            vec![eff(&TargetRef::Item(id), "light", "lit", "true")],
        )
    }

    /// fire.kindle and fire.set: a light in the hand, or a fire of the thing named. A kindle that names no
    /// fuel lights the stack that is laid here, else the heaviest fuel at hand. A flame is held to a share of the fuel by
    /// the grade; whether it takes is left to the laws.
    pub(super) fn ignite(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let set = c.port == "fire.set";
        let what = named(c, v, &["patient"])?;
        if let Some((id, it)) = what.filter(|(_, it)| is_light(&it.spec)) {
            return Ok(self.light_up(id, it, g));
        }
        match c.roles.get("patient") {
            None | Some(TargetRef::Item(_) | TargetRef::Place(_)) => {}
            // The wood of a store is a good, not a thing one can hold.
            Some(TargetRef::Good(_)) if !set => {}
            // A body, a door: nothing the store can burn.
            Some(_) => return Err(NO_FUEL),
        }
        let place = place_of(c, v, &["destination", "patient"])?;
        // Who sets the place on fire means its house; the stack laid there is lit by a kindle.
        let of_place = matches!(c.roles.get("patient"), Some(TargetRef::Place(_)));
        if set && of_place && v.house_burns && v.place == Some(place) {
            if share(g) <= 0.0 {
                return Ok(spoiled());
            }
            self.changes
                .push(ElementChange::HouseSet { place, by: c.actor });
            let at = TargetRef::Place(place);
            return Ok(done("lit", vec![eff(&at, "fire", "state", "lit")]));
        }
        let laid = self.fires.get(&place).cloned();
        let load = match what {
            Some((id, it)) => Some(load_of(c, id, it, 1.0)?),
            None if set || laid.is_some() => None,
            None => heaviest_fuel(v)
                .map(|(id, it)| load_of(c, id, it, 1.0))
                .transpose()?,
        };
        let mut fire = match (laid, &load) {
            (Some(mut fire), load) => {
                if let Some(l) = load {
                    fire.add(l.fuel.clone(), l.what.clone());
                }
                fire
            }
            (None, Some(l)) => Fire::of(l.fuel.clone(), l.what.clone(), c.actor),
            (None, None) => return Err(NO_FUEL),
        };
        if !(fire.fuel.dry_kg() > 0.0) {
            return Err(NO_FUEL);
        }
        // The thing did not catch and is where it was; a stack is laid all the same.
        if share(g) <= 0.0 && set {
            return Ok(spoiled());
        }
        if share(g) > 0.0 {
            if !fire.burning() {
                fire.fuel.aged_to = fire.fuel.aged_to.max(Instant::at_minute(self.minute));
            }
            fire.kindle(share(g));
            fire.by = c.actor;
        }
        self.lay(place, fire, load);
        Ok(if share(g) > 0.0 {
            self.fire_reply(place)
        } else {
            spoiled()
        })
    }

    /// Puts the fire of a place.
    fn put_fire(&mut self, place: PlaceId, fire: Fire) {
        self.fires.insert(place, fire);
        fires::settle(&mut self.fires);
    }

    /// Puts a fire with the fuel that was added to it.
    pub(super) fn lay(&mut self, place: PlaceId, fire: Fire, load: Option<Load>) {
        self.put_fire(place, fire);
        if let Some(l) = load {
            let left = l.left.as_ref().map(|x| x.shape);
            self.on_item(l.item, |it| {
                it.kg = l.left.as_ref().map_or(0.0, Lump::kg);
                it.wet_kg = l.left.as_ref().map(Lump::water_kg);
                it.lump = l.left.clone();
            });
            self.changes.push(ElementChange::FuelUsed {
                item: l.item,
                place,
                laid: l.fuel.stuff,
                left,
            });
        }
    }

    pub(super) fn feed(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let place = place_of(c, v, &["destination"])?;
        let mut fire = self.fires.get(&place).cloned().ok_or(NO_FIRE)?;
        let (id, it) = named(c, v, &["patient"])?
            .or_else(|| heaviest_fuel(v))
            .ok_or(NO_FUEL)?;
        if share(g) <= 0.0 {
            load_of(c, id, it, 1.0)?;
            return Ok(spoiled());
        }
        let load = load_of(c, id, it, share(g))?;
        fire.add(load.fuel.clone(), load.what.clone());
        self.lay(place, fire, Some(load));
        Ok(self.fire_reply(place))
    }

    pub(super) fn fan(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let place = place_of(c, v, &["patient"])?;
        self.burning_at(place)?;
        match g {
            ElGrade::Full => {
                if let Some(f) = self.fires.get_mut(&place) {
                    f.kindle(share(g));
                }
            }
            ElGrade::Partial => {}
            ElGrade::Spoil | ElGrade::Injury => return Ok(spoiled()),
        }
        Ok(self.fire_reply(place))
    }

    /// fire.carry: coals go from the fire here to the place named, and smoulder there; a torch takes the
    /// flame itself.
    pub(super) fn carry_fire(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let from = act_place(c, v)?;
        self.burning_at(from)?;
        let carries = |it: &PortItem| {
            is_light(&it.spec) || tagged(&it.spec, "coal_carrier") || tagged(&it.spec, "fireproof")
        };
        let (id, it) = named(c, v, &["patient"])?
            .or_else(|| first(v, |_, it| carries(it)))
            .ok_or(NO_CONTAINER)?;
        if !carries(it) {
            return Err(NO_CONTAINER);
        }
        if is_light(&it.spec) {
            return Ok(self.light_up(id, it, g));
        }
        let to = place_role(c, &["destination"]).ok_or(NO_PLACE)?;
        if to == from && share(g) > 0.0 {
            return Ok(self.fire_reply(from));
        }
        // The coals are a part of the fuel as it is, hot and alight as it is; what falls on the way burns out there.
        let source = self.fires.get_mut(&from).ok_or(NO_FIRE)?;
        let Shape {
            thick_m, inner_k, ..
        } = source.fuel.shape;
        let part = CARRIED_COALS_KG / source.fuel.kg();
        let mut fallen = source.fuel.take(part, &BTreeMap::new());
        source.restack();
        let mut coals = fallen.take(share(g), &BTreeMap::new());
        if !fallen.stuff.is_empty() {
            self.changes.push(ElementChange::Dropped {
                place: from,
                stuff: fallen.stuff,
            });
        }
        if !coals.stuff.is_empty() {
            stacked(&mut coals, thick_m, inner_k);
            let now = Instant::at_minute(self.minute);
            let mut fire = match self.fires.get(&to).cloned() {
                Some(mut fire) => {
                    if !fire.burning() {
                        fire.fuel.aged_to = fire.fuel.aged_to.max(now);
                    }
                    fire.add(coals, None);
                    fire
                }
                None => Fire::of(coals, None, c.actor),
            };
            // Coals set no more on fire than half a try with a flame does.
            fire.kindle(share(ElGrade::Partial));
            fire.by = c.actor;
            self.put_fire(to, fire);
        }
        fires::settle(&mut self.fires);
        Ok(if share(g) > 0.0 {
            self.fire_reply(to)
        } else {
            spoiled()
        })
    }

    /// The water within reach and its mean temperature.
    pub(super) fn water_at_hand(&self, v: &PortView) -> Option<(f64, f64)> {
        let (mut kg, mut heat) = (0.0, 0.0);
        for w in v.items.keys().filter_map(|i| self.store.water.get(i)) {
            kg += w.kg;
            heat += w.kg * w.temp_c;
        }
        (kg > 0.0).then(|| (kg, heat / kg))
    }

    /// Takes water from the vessels within reach, in the order of their ids.
    pub(super) fn spend_water(&mut self, v: &PortView, kg: f64) {
        let mut left = kg;
        for i in v.items.keys() {
            let take = self.store.water_kg(*i).min(left);
            if take > 0.0 {
                self.store.take_water(*i, take);
                left -= take;
            }
        }
    }

    /// fire.quench: a light in the hand and a small flame go out at once; a fire needs water enough
    /// (`quench_kg`) or, \[NEW\], a cover over its whole bed (a blanket, a spade of earth). The cover is the
    /// thing the call names (`cover`, the instrument of the frame) or, when that is the vessel with too little
    /// water, any cover at hand; one that is worn or broken is none (DECISIONS 45, 46). A partial grade leaves embers, a spoiled one wastes the water.
    pub(super) fn quench(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        if let Some((id, it)) = named(c, v, &["patient"])? {
            if !it.lit {
                return Err(NO_FIRE);
            }
            if share(g) <= 0.0 {
                return Ok(spoiled());
            }
            self.set_lit(id, false);
            return Ok(done(
                "out",
                vec![eff(&TargetRef::Item(id), "light", "lit", "false")],
            ));
        }
        if matches!(
            c.roles.get("patient"),
            Some(TargetRef::Actor(_) | TargetRef::Part(..))
        ) {
            return Err(NO_FIRE);
        }
        let place = place_of(c, v, &["patient"])?;
        let fire = self.burning_at(place)?;
        let cover = named(c, v, &["cover"])?
            .filter(|(_, it)| covers(it))
            .or_else(|| first(v, |_, it| covers(it)));
        let covered = bed_in_reach(bed_m2(fire)) && cover.is_some();
        let water = self.water_at_hand(v);
        let have = water.map_or(0.0, |(kg, _)| kg);
        let water_c = water.map_or(v.air_c, |(_, t)| t);
        let need = quench_kg(fire, water_c, v.boil_c);
        let drowned = have >= need;
        if share(g) <= 0.0 {
            self.spend_water(v, need.min(have));
            return Ok(spoiled());
        }
        if !drowned && !covered {
            return Err(NO_WATER);
        }
        if drowned {
            self.spend_water(v, need);
        }
        if let Some(f) = self.fires.get_mut(&place) {
            if g == ElGrade::Full {
                f.put_out();
            } else {
                f.die_down(share(ElGrade::Partial));
            }
            if drowned && need > 0.0 {
                let came = f.pour(need, water_c + ZERO_CELSIUS_K);
                self.changes.push(ElementChange::Poured(came));
            }
        }
        fires::settle(&mut self.fires);
        Ok(self.fire_reply(place))
    }

    /// fire.warm: he had the heat while he sat there (`Engine::sit_by_fire`).
    pub(super) fn warm(&self, c: &PortCall, v: &PortView) -> Done {
        self.flame(c, v, &["source", "destination"])?;
        Ok(done("warm", Vec::new()))
    }

    /// The flame a role names, else the fire of the place. The burn time of a torch is not in the view, so
    /// its power is not known.
    pub(super) fn flame(
        &self,
        c: &PortCall,
        v: &PortView,
        roles: &[&str],
    ) -> Result<Flame, &'static str> {
        if let Some((_, it)) = named(c, v, roles)? {
            if !it.lit {
                return Err(NO_FIRE);
            }
            let kind = match it.spec.as_str() {
                "candle" => SourceKind::Candle,
                "lamp" | "oil_lamp" => SourceKind::OilLamp,
                _ => return Err(NO_ENV),
            };
            let watts = FireSource::new(kind, it.kg).power_w().map_err(|_| NO_ENV)?;
            return Ok(Flame {
                watts,
                lasts_s: f64::INFINITY,
            });
        }
        let f = self.burning_at(place_of(c, v, roles)?)?;
        Ok(Flame {
            watts: f.power_w(),
            lasts_s: f.outlook_s(),
        })
    }

    /// fire.heat: boil, melt or warm, with the flame that touches one pot.
    pub(super) fn heat(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let mut flame = self.flame(c, v, &["instrument", "source"])?;
        flame.watts = flame.watts.min(FLAME_CONTACT_KW_M2 * 1000.0 * POT_AREA_M2);
        if !(flame.watts > 0.0) {
            return Err(NO_FIRE);
        }
        match c.cls.as_str() {
            "el.melt_snow" => self.melt(c, v, g, &flame),
            "el.boil" => self.boil(c, v, g, &flame),
            _ => self.heat_thing(c, v, g, &flame),
        }
    }

    /// Seconds of heating: those of the call, else as long as the energy takes, but no longer than the fire
    /// lasts. The seconds of a call were so bounded when the act began (`Engine::heating_time`), and by its
    /// end they have passed: what the fire has left then does not count.
    pub(super) fn heating_s(c: &PortCall, need_j: f64, flame: &Flame) -> f64 {
        c.seconds
            .unwrap_or_else(|| (need_j / flame.watts).min(flame.lasts_s))
            .max(0.0)
    }

    /// Boils the water in the vessel of the work (`fire_vessel`). Water named in another vessel is poured
    /// over first, as much as there is room for; an empty vessel is filled at the source.
    pub(super) fn boil(&mut self, c: &PortCall, v: &PortView, g: ElGrade, flame: &Flame) -> Done {
        let what = named(c, v, &["patient"])?;
        let (id, it) = fire_vessel(c, v, what)?;
        match what.map(|(from, _)| from).filter(|from| *from != id) {
            Some(from) => {
                let w = self.store.water.get(&from).copied().ok_or(NO_WATER)?;
                let kg = w.kg.min(self.room_kg(id, it));
                if !(kg > 0.0) {
                    return Err(NO_CONTAINER);
                }
                self.store.pour_over(from, id, kg);
            }
            None if self.store.water_kg(id) <= 0.0 => {
                // Not the seconds of the call: they are the heating of this water, and `Engine::heating_time`
                // reckoned them for the rain of one step.
                self.fill(c, v, id, it, 1.0, STEP_S)?;
            }
            None => {}
        }
        if share(g) <= 0.0 {
            // The pot tipped over.
            self.store.take_water(id, f64::INFINITY);
            return Ok(spoiled());
        }
        self.heat_water(c, id, v.boil_c, v.boil_c, g, flame)
    }

    /// Heats the water of a vessel to a goal; past the boiling point the rest of the energy makes steam.
    pub(super) fn heat_water(
        &mut self,
        c: &PortCall,
        id: ItemId,
        goal_c: f64,
        boil_c: f64,
        g: ElGrade,
        flame: &Flame,
    ) -> Done {
        let w = self.store.water.get_mut(&id).ok_or(NO_WATER)?;
        let j_per_c = w.kg * c.physics.water_c_j_kg_k;
        let need = (j_per_c * (goal_c - w.temp_c)).max(0.0);
        let to_boil = (j_per_c * (boil_c - w.temp_c)).max(0.0);
        let secs = Self::heating_s(c, need, flame);
        let e = flame.watts * secs * share(g);
        let had_kg = w.kg;
        let state = if e >= to_boil * (1.0 - ROUNDING) {
            w.temp_c = w.temp_c.max(boil_c);
            w.boiled = true;
            w.kg -= (e - to_boil).max(0.0) / c.physics.vaporization_j_kg;
            "boiling"
        } else {
            w.temp_c += e / j_per_c;
            if e >= need * (1.0 - ROUNDING) {
                "hot"
            } else {
                "warming"
            }
        };
        let (temp, boiled, gone) = (w.temp_c, w.boiled, w.kg <= WATER_EPS_KG);
        let steam_kg = had_kg - w.kg.max(0.0);
        self.store.flows.push(Flow::Heated {
            item: id,
            temp_c: temp,
            boiled,
            steam_kg,
        });
        if gone {
            self.store.water.remove(&id);
        }
        let at = TargetRef::Item(id);
        let effects = vec![
            eff(&at, "thing", "temp_c", format!("{temp:.1}")),
            eff(&at, "water", "boiled", boiled.to_string()),
        ];
        Ok(PortReply {
            seconds: Some(secs),
            ..done(state, effects)
        })
    }

    /// Warms the water in a vessel, or a dry thing, to the heat of warmed food. The world keeps no
    /// temperature of a dry thing: the reply names the one it reaches, taken like water (as the scenes do).
    pub(super) fn heat_thing(
        &mut self,
        c: &PortCall,
        v: &PortView,
        g: ElGrade,
        flame: &Flame,
    ) -> Done {
        if matches!(
            c.roles.get("patient"),
            Some(TargetRef::Actor(_) | TargetRef::Part(..))
        ) {
            return Err(NO_ITEM);
        }
        let (id, it) = named(c, v, &["patient"])?
            .or_else(|| first(v, |i, _| self.store.water_kg(i) > 0.0))
            .ok_or(NO_ITEM)?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        if self.store.water_kg(id) > 0.0 {
            return self.heat_water(c, id, REHEAT_C, v.boil_c, g, flame);
        }
        if !(it.kg > 0.0) {
            return Err(NO_ITEM);
        }
        let j_per_c = it.kg * c.physics.water_c_j_kg_k;
        let need = (j_per_c * (REHEAT_C - v.air_c)).max(0.0);
        let secs = Self::heating_s(c, need, flame);
        let e = flame.watts * secs * share(g);
        let state = if e >= need * (1.0 - ROUNDING) {
            "hot"
        } else {
            "warming"
        };
        let effects = vec![eff(
            &TargetRef::Item(id),
            "thing",
            "temp_c",
            format!("{:.1}", v.air_c + e / j_per_c),
        )];
        Ok(PortReply {
            seconds: Some(secs),
            ..done(state, effects)
        })
    }

    /// Melts snow at the temperature of the air into the vessel of the work (`fire_vessel`): the amount
    /// named, else as much as the vessel takes. Snow held as a thing is used up; snow of the ground is the judge's business.
    pub(super) fn melt(&mut self, c: &PortCall, v: &PortView, g: ElGrade, flame: &Flame) -> Done {
        let snow = named(c, v, &["patient"])?;
        let (id, it) = fire_vessel(c, v, None)?;
        let room = self.room_kg(id, it);
        if !(room > 0.0) {
            return Err(NO_CONTAINER);
        }
        let want = c
            .amount
            .unwrap_or(room)
            .min(room)
            .min(snow.map_or(f64::INFINITY, |(_, s)| s.kg));
        if !(want > 0.0) {
            return Err(NO_ITEM);
        }
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        let j_kg = c.physics.ice_c_j_kg_k * (0.0 - v.air_c.min(0.0)) + c.physics.fusion_j_kg;
        let secs = Self::heating_s(c, want * j_kg, flame);
        let kg = (flame.watts * secs * share(g) / j_kg).min(want);
        self.store.add_water(
            id,
            HeldWater {
                kg,
                temp_c: 0.0,
                boiled: false,
            },
        );
        if let Some((s, _)) = snow {
            self.lose_mass(s, kg);
            self.changes.push(ElementChange::Melted { item: s, kg });
        }
        let state = if kg >= want * (1.0 - ROUNDING) {
            "melted"
        } else {
            "melting"
        };
        Ok(PortReply {
            seconds: Some(secs),
            ..done(
                state,
                vec![eff(
                    &TargetRef::Item(id),
                    "water",
                    "kg",
                    format!("+{kg:.3}"),
                )],
            )
        })
    }

    /// fire.light: a lit light is held up; a spoiled try puts it out.
    pub(super) fn light(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let light = named(c, v, &["patient", "instrument"])?
            .or_else(|| first(v, |_, it| it.lit && is_light(&it.spec)));
        let (id, _) = light.filter(|(_, it)| it.lit).ok_or(NO_FIRE)?;
        if share(g) <= 0.0 {
            self.set_lit(id, false);
            return Ok(spoiled());
        }
        Ok(done(
            "raised",
            vec![eff(&TargetRef::Item(id), "light", "raised", "true")],
        ))
    }
}
