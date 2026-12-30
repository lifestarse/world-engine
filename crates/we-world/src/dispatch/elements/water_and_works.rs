//! Port calls that draw, carry and pour water, wet or dry things and bodies, and build earthworks and shelters.

use super::*;

impl WorldPorts {
    pub(super) fn room_kg(&self, id: ItemId, it: &PortItem) -> f64 {
        (vessel_kg(it).unwrap_or(0.0) - self.store.water_kg(id)).max(0.0)
    }

    /// Fills a vessel from the source of the place, else with the rain that falls into it in `rain_s` seconds.
    pub(super) fn fill(
        &mut self,
        c: &PortCall,
        v: &PortView,
        id: ItemId,
        it: &PortItem,
        part: f64,
        rain_s: f64,
    ) -> Result<f64, &'static str> {
        let room = self.room_kg(id, it);
        if !(room > 0.0) {
            return Err(NO_CONTAINER);
        }
        let (most, temp_c) = if v.water_source {
            (
                f64::INFINITY,
                v.water_c.filter(|t| t.is_finite()).ok_or(NO_ENV)?,
            )
        } else if !v.indoors && v.rain_mm_h > 0.0 {
            // 1 kg of water is 1 L; rain has the temperature of the air it falls through.
            let mouth = pot_area(vessel_kg(it).unwrap_or(0.0) / 1000.0);
            (rain_kg(v.rain_mm_h, mouth, rain_s), v.air_c.max(0.0))
        } else {
            return Err(NO_WATER);
        };
        let kg = c.amount.unwrap_or(room).max(0.0).min(room).min(most) * part;
        self.store.add_water(
            id,
            HeldWater {
                kg,
                temp_c,
                boiled: false,
            },
        );
        Ok(kg)
    }

    pub(super) fn draw(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let vessel =
            named(c, v, &["destination"])?.or_else(|| first(v, |i, it| self.room_kg(i, it) > 0.0));
        let (id, it) = vessel.ok_or(NO_CONTAINER)?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        let kg = self.fill(c, v, id, it, share(g), c.seconds.unwrap_or(STEP_S))?;
        Ok(done(
            "drawn",
            vec![eff(
                &TargetRef::Item(id),
                "water",
                "kg",
                format!("+{kg:.3}"),
            )],
        ))
    }

    /// The vessel with water a role names, else the first within reach.
    pub(super) fn full_vessel(
        &self,
        c: &PortCall,
        v: &PortView,
        roles: &[&str],
    ) -> Result<(ItemId, HeldWater), &'static str> {
        let (id, _) = named(c, v, roles)?
            .or_else(|| first(v, |i, _| self.store.water_kg(i) > 0.0))
            .ok_or(NO_WATER)?;
        self.store.water.get(&id).map(|w| (id, *w)).ok_or(NO_WATER)
    }

    /// water.carry: the vessel goes with its bearer; what the grade does not bring along is spilled.
    pub(super) fn carry_water(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let (id, w) = self.full_vessel(c, v, &["patient"])?;
        let lost = w.kg * (1.0 - share(g));
        self.store.take_water(id, lost);
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        Ok(done(
            "carried",
            vec![eff(
                &TargetRef::Item(id),
                "water",
                "kg",
                format!("-{lost:.3}"),
            )],
        ))
    }

    /// water.pour: into a vessel (no more than it takes), over a thing, a person or the fire of a place, or
    /// on the ground. A partial grade spills half on the way, a spoiled one all of it.
    pub(super) fn pour(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let (from, w) = self.full_vessel(c, v, &["source"])?;
        let out = c.amount.map_or(w.kg, |a| a.max(0.0).min(w.kg));
        if share(g) <= 0.0 {
            self.store.take_water(from, out);
            return Ok(spoiled());
        }
        let into = named(c, v, &["destination"])?;
        let mut kg = out * share(g);
        let mut effects = Vec::new();
        // What goes out of the vessel and into no other.
        let mut spilled = kg / share(g);
        if let Some((id, it)) = into {
            let at = TargetRef::Item(id);
            if vessel_kg(it).is_some() {
                kg = kg.min(self.room_kg(id, it));
                if id == from || !(kg > 0.0) {
                    return Err(NO_CONTAINER);
                }
                self.store.pour_over(from, id, kg);
                spilled = kg / share(g) - kg;
                effects.push(eff(&at, "water", "kg", format!("+{kg:.3}")));
            } else if kg > 0.0 {
                self.on_item(id, |it| it.wet_by(kg));
                self.changes.push(ElementChange::Wet {
                    item: id,
                    soak_kg: kg,
                });
                effects.push(eff(&at, "thing", "wet", "true"));
                if it.lit {
                    self.set_lit(id, false);
                    effects.push(eff(&at, "light", "lit", "false"));
                }
            }
        } else if let Some(TargetRef::Actor(who) | TargetRef::Part(who, _)) =
            c.roles.get("destination")
        {
            self.changes.push(ElementChange::WetBody { who: *who, kg });
            effects.push(eff(&TargetRef::Actor(*who), "body", "wet", "true"));
        } else if let Some(place) = place_role(c, &["destination"]) {
            if let Some(f) = self.fires.get_mut(&place).filter(|_| kg > 0.0) {
                if f.burning() && kg >= quench_kg(f, w.temp_c, v.boil_c) {
                    f.put_out();
                }
                let came = f.pour(kg, w.temp_c + ZERO_CELSIUS_K);
                self.changes.push(ElementChange::Poured(came));
                effects = self.fire_reply(place).effects;
            }
        }
        let taken = kg / share(g);
        self.store.take_water(from, spilled);
        effects.push(eff(
            &TargetRef::Item(from),
            "water",
            "kg",
            format!("-{taken:.3}"),
        ));
        Ok(done("poured", effects))
    }

    /// fire.dry and water.dry. The view carries no sun, so in the open only the air dries. It dries the
    /// clothes on a body anyway (the body step), so there the call adds nothing without a fire. When a thing
    /// with unknown water would be dry nobody knows: the call fails.
    pub(super) fn dry(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let by_fire = c.port == "fire.dry";
        let secs = c.seconds.unwrap_or(STEP_S).max(0.0);
        let mut w_m2 = 0.0;
        let mut fire_s = secs;
        if by_fire {
            let f = self.flame(c, v, &["instrument", "source"])?;
            w_m2 = point_flux_kw_m2(f.watts, DRY_AT_M).min(CONTINUOUS_SAFE_KW_M2) * 1000.0;
            fire_s = secs.min(f.lasts_s);
        }
        let what = match c.roles.get("patient") {
            None => {
                let mut wettest: Option<(ItemId, &PortItem)> = None;
                // A thing with unknown water (None) comes after every one with known water. The water that belongs to a
                // thing, as to bread, makes it not wet.
                for (i, it) in v
                    .items
                    .iter()
                    .filter(|(_, it)| it.wet && it.wet_kg.is_none_or(|w| w > 0.0))
                {
                    if wettest.is_none_or(|(_, b)| it.wet_kg > b.wet_kg) {
                        wettest = Some((*i, it));
                    }
                }
                wettest
            }
            Some(TargetRef::Actor(_)) => None,
            Some(_) => Some(named(c, v, &["patient"])?.ok_or(NO_ITEM)?),
        };
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        let by_flame = |area_m2: f64| w_m2 * area_m2 * fire_s / c.physics.vaporization_j_kg;
        let Some((id, it)) = what else {
            let who = c
                .roles
                .get("patient")
                .and_then(TargetRef::actor)
                .unwrap_or(c.actor);
            let kg = by_flame(BODY_AREA_M2) * share(g);
            if kg > 0.0 {
                self.changes.push(ElementChange::DriedBody { who, kg });
            }
            return Ok(PortReply {
                seconds: Some(secs),
                ..done(
                    "drying",
                    vec![eff(
                        &TargetRef::Actor(who),
                        "body",
                        "dried_kg",
                        format!("{kg:.4}"),
                    )],
                )
            });
        };
        let wet_kg = it.wet_kg.ok_or(NO_ENV)?;
        // The area of a loose thing by its mass.
        let area = (it.kg * 2.0).max(0.05);
        let rained_on = !v.indoors && v.rain_mm_h > 0.0;
        let by_air = if by_fire || rained_on {
            0.0
        } else {
            dry_kg(0.0, v.air_c, v.humidity, area, secs)
        };
        let mut kg = ((by_flame(area) + by_air) * share(g)).min(wet_kg);
        if wet_kg - kg <= DRY_KG {
            kg = wet_kg;
        }
        if kg > 0.0 {
            self.on_item(id, |x| x.dry_by(kg));
            self.changes.push(ElementChange::Dried { item: id, kg });
        }
        let state = if kg >= wet_kg { "dry" } else { "damp" };
        Ok(PortReply {
            seconds: Some(secs),
            ..done(
                state,
                vec![eff(&TargetRef::Item(id), "thing", "wet", state)],
            )
        })
    }

    /// Adds the share an act of `who` did to a work of `kind` at a place; returns the share done now. It goes
    /// on with an unfinished one, his own before that of another; else his finished one stays as it is; else
    /// he begins a new one. Whoever worked on it last is its maker.
    pub(super) fn work_on(&mut self, place: PlaceId, kind: &str, who: ActorId, add: f64) -> f64 {
        let all = self.features.entry(place).or_default();
        let open = |f: &Feature| f.kind == kind && f.frac < 1.0;
        let found = all
            .iter()
            .position(|f| open(f) && f.by == who)
            .or_else(|| all.iter().position(open))
            .or_else(|| all.iter().position(|f| f.kind == kind && f.by == who));
        let i = found.unwrap_or(all.len());
        if i == all.len() {
            all.push(Feature {
                kind: kind.into(),
                by: who,
                frac: 0.0,
                minute: self.minute,
            });
        }
        let f = &mut all[i];
        f.frac = (f.frac + add).min(1.0);
        f.by = who;
        f.minute = self.minute;
        f.frac
    }

    /// Dam, ditch, pit, drain and ice hole: the share of the job this act did is added.
    pub(super) fn work(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let place = place_of(c, v, &["patient", "place", "destination"])?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        let kind = match (c.port.as_str(), c.cls.as_str()) {
            ("water.dam", _) => "dam",
            ("water.drain", _) => "drained",
            ("water.break_ice", _) => "ice_hole",
            (_, "el.dig_pit") => "pit",
            _ => "ditch",
        };
        let done_of = |w: &Self| -> f64 {
            let all = w.features.get(&place).into_iter().flatten();
            all.filter(|f| f.kind == kind).map(|f| f.frac).sum()
        };
        let was = done_of(self);
        let now = self.work_on(place, kind, c.actor, share(g));
        let row = data().classes.get(&c.cls);
        let work = row.and_then(|r| data().world.work.get(&r.work));
        if let Some(work) = work.filter(|_| kind != "ice_hole") {
            let m3 = (done_of(self) - was) * work.earth_m3(c.amount);
            self.changes.push(ElementChange::Earth { place, kind, m3 });
        }
        let state = if now >= 1.0 { "finished" } else { "partial" };
        Ok(PortReply {
            seconds: c.seconds,
            made: Some(kind.into()),
            ..done(
                state,
                vec![eff(
                    &TargetRef::Place(place),
                    "earth",
                    kind,
                    format!("{now:.2}"),
                )],
            )
        })
    }

    /// hazard.shelter: builds one, or takes the cover there is. The record of a scene names no kind of shelter
    /// and all give the same cover, so a half-built one is finished in whatever way the act builds. The thing
    /// the act builds with (`material`: a blanket or a cloak as the sheet) stays at the place.
    pub(super) fn shelter(&mut self, c: &PortCall, v: &PortView, g: ElGrade) -> Done {
        let place = place_of(c, v, &["destination", "place"])?;
        if share(g) <= 0.0 {
            return Ok(spoiled());
        }
        if c.cls != "el.build_shelter" {
            let built = shelter_share(&self.features, place) * SHELTER_COVER;
            return Ok(done(
                "sheltered",
                vec![eff(
                    &TargetRef::Actor(c.actor),
                    "hazard",
                    "sheltered",
                    format!("{:.2}", built.max(TAKE_COVER * share(g))),
                )],
            ));
        }
        let material = named(c, v, &["material"])?;
        let now = self.work_on(place, SHELTER, c.actor, share(g));
        if let Some((id, _)) = material {
            self.build_in(id, place);
        }
        let state = if now >= 1.0 { "finished" } else { "partial" };
        let effects = vec![eff(
            &TargetRef::Place(place),
            "shelter",
            "share",
            format!("{now:.2}"),
        )];
        Ok(PortReply {
            seconds: c.seconds,
            made: c.method.clone(),
            ..done(state, effects)
        })
    }

    /// A thing goes into a work at a place: from any other place it is out of reach.
    pub(super) fn build_in(&mut self, id: ItemId, place: PlaceId) {
        for v in self.views.values_mut().filter(|v| v.place != Some(place)) {
            v.items.remove(&id);
        }
        self.changes
            .push(ElementChange::BuiltIn { item: id, place });
    }

    pub(super) fn wallow(&mut self, c: &PortCall, g: ElGrade) -> PortReply {
        if share(g) <= 0.0 {
            return spoiled();
        }
        let who = c
            .roles
            .get("patient")
            .and_then(TargetRef::actor)
            .unwrap_or(c.actor);
        self.changes.push(ElementChange::SoakBody { who });
        done(
            "soaked",
            vec![eff(&TargetRef::Actor(who), "body", "wet", "true")],
        )
    }
}
