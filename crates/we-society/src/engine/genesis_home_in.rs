use super::*;

impl SocietyEngine {
    pub(in super::super) fn rural_here(s: &Settlement, round_km2: f64) -> u64 {
        let density = s.rural as f64 / round_km2.max(1e-9);
        if density < WILD_PEOPLE_PER_KM2 {
            0
        } else {
            s.rural
                .min(RURAL_MAX_PEOPLE)
                .min(math::round_half_even(density * RURAL_REACH_KM2) as u64)
        }
    }

    pub(in super::super) fn point(
        h: &dyn PlanetHandle,
        m: &PoliticalMap,
        s: &Settlement,
        lat: f64,
        lon: f64,
        local: u64,
    ) -> ScenePoint {
        let cell = h.nearest(lat, lon);
        let info = h.cell(cell);
        let prov = m.provinces.iter().find(|p| p.province_id == s.province_id);
        ScenePoint {
            planet: m.planet.clone(),
            year: m.year,
            lat,
            lon,
            cell,
            biome: info
                .as_ref()
                .map(|i| i.biome.clone())
                .unwrap_or_else(|| key("barren", "barren")),
            elev_m: info.as_ref().map_or(0.0, |i| i.elev_m),
            t_mean_c: info.as_ref().map_or(0.0, |i| i.t_mean_c),
            is_land: info.as_ref().is_some_and(|i| i.is_land),
            settlement_id: s.settlement_id,
            settlement_name: s.name.clone(),
            province_id: s.province_id,
            province_name: prov.map(|p| p.name.clone()).unwrap_or_default(),
            country_id: s.country_id,
            country_name: s
                .country_id
                .and_then(|c| m.countries.iter().find(|x| x.country_id == c))
                .map(|c| c.name.clone()),
            local_people: local,
            tech: m.tech,
        }
    }

    /// Keep a point in the settlement's medium: slide back to the centre, then rings around it.
    pub(in super::super) fn settle(
        h: &dyn PlanetHandle,
        centre: (f64, f64),
        p: (f64, f64),
        land: bool,
        r_km: f64,
    ) -> (f64, f64) {
        let ok = |q: (f64, f64)| {
            h.cell(h.nearest(q.0, q.1))
                .is_some_and(|c| c.is_land == land)
        };
        for k in 0..8 {
            let f = 1.0 - f64::from(k) / 8.0;
            let q = (
                centre.0 + (p.0 - centre.0) * f,
                centre.1 + (p.1 - centre.1) * f,
            );
            if ok(q) {
                return q;
            }
        }
        for ring in [1.0, 2.0, 4.0, 8.0, 16.0, 32.0] {
            for d in 0..12 {
                let q = offset(centre.0, centre.1, ring, f64::from(d) / 12.0, r_km);
                if ok(q) {
                    return q;
                }
            }
        }
        centre
    }

    pub fn try_scene_point(
        &self,
        h: &dyn PlanetHandle,
        m: &PoliticalMap,
        q: &PlaceQuery,
    ) -> Result<ScenePoint, SocietyError> {
        let s = Self::settlement(m, q.settlement_id).ok_or(SocietyError::UnknownSettlement)?;
        if !(0.0..1.0).contains(&q.roll) {
            return Err(SocietyError::BadRoll);
        }
        let r_km = h.card().radius_m / 1000.0;
        let share = if s.population == 0 {
            0.0
        } else {
            s.urban as f64 / s.population as f64
        };
        let land = h.cell(s.cell).is_some_and(|c| c.is_land);
        let (free, cell_km2, round) = Self::around(h, m, s);
        let frac = |x: f64| x - x.floor();
        let centre = (s.lat, s.lon);
        let (base, reach, u, local) = if q.roll < share {
            (
                centre,
                math::sqrt(s.urban as f64 / CITY_PEOPLE_PER_KM2 / std::f64::consts::PI),
                q.roll / share,
                s.urban,
            )
        } else {
            let u = if share >= 1.0 {
                0.0
            } else {
                (q.roll - share) / (1.0 - share)
            };
            let base = if free.is_empty() {
                centre
            } else {
                let c = free[((u * free.len() as f64).floor() as usize).min(free.len() - 1)];
                h.cell(c)
                    .map_or(centre, |i| (i.center.lat_deg, i.center.lon_deg))
            };
            (
                base,
                0.5 * math::sqrt(cell_km2 / std::f64::consts::PI),
                u,
                Self::rural_here(s, round),
            )
        };
        let p = offset(
            base.0,
            base.1,
            reach * math::sqrt(frac(31.0 * u)),
            frac(97.0 * u),
            r_km,
        );
        let p = Self::settle(h, centre, p, land, r_km);
        Ok(Self::point(h, m, s, p.0, p.1, local))
    }

    pub fn try_point_at(
        &self,
        h: &dyn PlanetHandle,
        m: &PoliticalMap,
        lat: f64,
        lon: f64,
    ) -> Option<ScenePoint> {
        let r_km = h.card().radius_m / 1000.0;
        let s = m.settlements.iter().min_by(|a, b| {
            gc_km((a.lat, a.lon), (lat, lon), r_km)
                .total_cmp(&gc_km((b.lat, b.lon), (lat, lon), r_km))
                .then(a.settlement_id.cmp(&b.settlement_id))
        })?;
        let d = gc_km((s.lat, s.lon), (lat, lon), r_km);
        let (_, _, round) = Self::around(h, m, s);
        let local = if d <= math::sqrt(s.urban as f64 / CITY_PEOPLE_PER_KM2 / std::f64::consts::PI)
        {
            s.urban
        } else if d <= math::sqrt(round / std::f64::consts::PI) {
            Self::rural_here(s, round)
        } else {
            0
        };
        Some(Self::point(h, m, s, lat, lon, local))
    }

    pub(in super::super) fn same_landmass(h: &dyn PlanetHandle, a: CellId, b: CellId) -> bool {
        let land = |c: CellId| h.cell(c).filter(|i| i.is_land);
        if land(a).is_none() || land(b).is_none() {
            return false;
        }
        let mut seen: BTreeSet<CellId> = [a].into_iter().collect();
        let mut q: VecDeque<CellId> = [a].into_iter().collect();
        while let Some(c) = q.pop_front() {
            if c == b {
                return true;
            }
            for n in land(c).map(|i| i.neighbors).unwrap_or_default() {
                if land(n).is_some() && seen.insert(n) {
                    q.push_back(n);
                }
            }
        }
        false
    }

    // ------------------------------------------------------------------ genesis home (F.4, F.5)

    pub fn try_genesis_home(
        &self,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        year: CosmicYear,
    ) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyError> {
        self.genesis_home_in(&self.tech, h, c, b, spec, year, None)
    }

    /// The home, and \[NEW\] the caller's test 'ok' of the home settlement's coordinates (lat, lon):
    /// with it, only a settlement that passes can become the home, and up to `HOME_TRIES_TESTED`
    /// settlements are tried instead of `HOME_TRIES`. The society knows a cell by its annual mean only;
    /// the caller knows the weather and the body (requests: a home where the body model kills
    /// everybody in the first hot season). A relative who lives away from home lives in a settlement
    /// that passes too: the place drawn for him, else the next one of the neighbour list that does;
    /// when none of them does, the household is drawn without neighbour settlements. Only the drawn
    /// places are tested, because the caller's test may be costly.
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn genesis_home_in(
        &self,
        cfg: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        year: CosmicYear,
        ok: Option<&dyn Fn(f64, f64) -> bool>,
    ) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyError> {
        let (w, sp) = self.genesis_world(cfg, h, c, b, spec, year)?;
        let species = w.species[sp].id;
        let (map, mut lore) = self.map_with(&w, year, year.0.floor() as Year, Some(sp))?;
        lore.species = Some(species);
        let seed = w.seed;
        let st = stream(seed, DOM_HOME);
        let in_town = st.unit("in-town") < tech(map.tech).urban;
        let has = |s: &Settlement| {
            s.species
                .iter()
                .any(|x| x.species_id == species && x.people > 0)
        };
        let weight = |s: &Settlement| if in_town { s.urban } else { s.rural } as f64;
        let mut order: Vec<(f64, &Settlement)> = map
            .settlements
            .iter()
            .filter(|s| {
                s.country_id.is_some()
                    && weight(s) > 0.0
                    && has(s)
                    && h.cell(s.cell).is_some_and(|c| c.is_land)
            })
            .map(|s| {
                (
                    -math::ln(st.unit(("town", s.settlement_id)).max(1e-12)) / weight(s),
                    s,
                )
            })
            .collect();
        order.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.settlement_id.cmp(&b.1.settlement_id))
        });
        let mut found = None;
        let tries = if ok.is_some() {
            HOME_TRIES_TESTED
        } else {
            HOME_TRIES
        };
        'search: for (_, s) in order.iter().take(tries) {
            if ok.is_some_and(|f| !f(s.lat, s.lon)) {
                continue;
            }
            let share = if s.population == 0 {
                0.0
            } else {
                s.urban as f64 / s.population as f64
            };
            for k in 0..24u32 {
                let u = st.unit(("spot", s.settlement_id, k)).min(0.999_999);
                let roll = if in_town {
                    u * share
                } else {
                    share + u * (1.0 - share)
                };
                let Ok(p) = self.try_scene_point(
                    h,
                    &map,
                    &PlaceQuery {
                        settlement_id: s.settlement_id,
                        roll: roll.min(0.999_999_9),
                    },
                ) else {
                    continue;
                };
                let Some(at) = self.try_point_at(h, &map, p.lat, p.lon) else {
                    continue;
                };
                if at.settlement_id == s.settlement_id
                    && at.is_land
                    && at.local_people > 0
                    && h.sample(at.lat, at.lon).river_q_m3s.is_none()
                {
                    found = Some((*s, at));
                    break 'search;
                }
            }
        }
        let (home, point) = found.ok_or(SocietyError::NoHome)?;
        // Neighbour settlements for relatives.
        let r_km = h.card().radius_m / 1000.0;
        let mut near: Vec<&Settlement> = Vec::new();
        let mut coords: BTreeSet<(u64, u64)> = [(home.lat.to_bits(), home.lon.to_bits())]
            .into_iter()
            .collect();
        let mut cand: Vec<&Settlement> = map
            .settlements
            .iter()
            .filter(|s| s.population > 0 && has(s) && s.settlement_id != home.settlement_id)
            .collect();
        cand.sort_by(|a, b| {
            (a.country_id != home.country_id)
                .cmp(&(b.country_id != home.country_id))
                .then(
                    gc_km((a.lat, a.lon), (home.lat, home.lon), r_km).total_cmp(&gc_km(
                        (b.lat, b.lon),
                        (home.lat, home.lon),
                        r_km,
                    )),
                )
                .then(a.settlement_id.cmp(&b.settlement_id))
        });
        for s in cand {
            if near.len() >= 16 {
                break;
            }
            if coords.insert((s.lat.to_bits(), s.lon.to_bits()))
                && Self::same_landmass(h, home.cell, s.cell)
            {
                near.push(s);
            }
        }
        let lang = lore
            .prov_lang
            .get(home.province_id.0 as usize)
            .copied()
            .unwrap_or(0);
        let reasons = lore
            .site_reasons
            .get(&home.settlement_id)
            .cloned()
            .ok_or(SocietyError::UnknownSettlement)?;
        let draw = |near: usize| {
            crate::household::Household::draw(&crate::household::HomeInput {
                seed,
                tier: map.tech,
                in_town,
                capital: home.tier.as_str() == "capital",
                rank: tier_of(home.urban).rank(),
                reasons: &reasons,
                near,
                country: home.country_id.map_or(0, |c| c.0),
                t_mean_c: point.t_mean_c,
            })
        };
        let mut details = draw(near.len())?;
        if let Some(f) = ok {
            let mut verdicts: Vec<Option<bool>> = vec![None; near.len()];
            let mut passes =
                |k: usize| *verdicts[k].get_or_insert_with(|| f(near[k].lat, near[k].lon));
            let mut refused = false;
            for p in &mut details.people {
                let Some(k) = p.away else { continue };
                p.away = (0..near.len())
                    .map(|d| (k + d) % near.len())
                    .find(|j| passes(*j));
                refused |= p.away.is_none();
            }
            if refused {
                // No neighbour settlement passes: the same draws with nobody away, so that the
                // housing knows of a parent who lives at home.
                details = draw(0)?;
            }
        }
        let name_seed = w.planet.seed.0 ^ seed;
        let tier = map.tech.index() as u8;
        let people = details
            .people
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let at = p.away.and_then(|k| near.get(k).copied()).unwrap_or(home);
                let id: PersonId = we_core::id::derive_id(st, ("person", i as u32, p.relation));
                let sex = crate::household::person_sex(seed, p.relation, id);
                let occupation = if crate::household::known_person_works(p.relation) {
                    // The job rows open where the person lives (the home: the household's town flag;
                    // a neighbour settlement: town when urban outnumbers rural).
                    let reasons = lore
                        .site_reasons
                        .get(&at.settlement_id)
                        .ok_or(SocietyError::UnknownSettlement)?;
                    let town = if p.away.is_some() {
                        at.urban > at.rural
                    } else {
                        in_town
                    };
                    let rank = tier_of(at.urban).rank();
                    let job = if crate::household::works_with_head(p.relation) {
                        // Always at home, so these are the rows the head's own job was drawn from.
                        crate::household::coworker_job(
                            seed,
                            id,
                            tier,
                            rank,
                            town,
                            reasons,
                            &details.workplace,
                        )?
                    } else {
                        crate::household::person_job(seed, id, tier, rank, town, reasons)?
                    };
                    Some(pack_key(&job)?)
                } else {
                    None
                };
                Ok(KnownPerson {
                    person_id: id,
                    name: self.person_name(name_seed, lang, id, sex),
                    relation: RelationKey::new(p.relation)
                        .unwrap_or_else(|_| unreachable!("static relation key")),
                    settlement_id: at.settlement_id,
                    city: at.name.clone(),
                    sex: Some(sex),
                    occupation,
                })
            })
            .collect::<Result<Vec<_>, SocietyError>>()?;
        let street = self.name(
            name_seed,
            lang,
            NameKind::Street,
            NameKey::raw(&format!("street:{}:{}", home.cell.0, details.street)),
            || format!("Street {}", details.street),
        );
        let address = match details.flat {
            Some(f) => format!("{street} {}-{f}", details.house),
            None => format!("{street} {}", details.house),
        };
        let setup = HomeSetup {
            city_id: home.settlement_id,
            city_kind: tier_key(details.place_kind),
            housing: prop(details.housing),
            occupation: pack_key(&details.occupation)?,
            workplace: pack_key(&details.workplace)?,
            address,
            currency: CurrencyKey::new(format!("currency.{}", home.country_id.map_or(0, |c| c.0)))
                .unwrap_or_else(|_| unreachable!("dotted key")),
            monthly_income: Money(details.income),
            monthly_rent: Money(details.rent),
            savings: Money(details.savings),
            people,
            belongings: details
                .belongings
                .iter()
                .map(|g| pack_key::<GoodId>(g))
                .collect::<Result<Vec<_>, _>>()?,
            point,
        };
        Ok((map, setup, lore))
    }
}

/// The polity world behind the port's polity facade (s04 B.5).
impl PolityQuery for crate::world::PolityWorld {
    fn now(&self) -> f64 {
        crate::world::PolityWorld::now(self)
    }
    fn year(&self) -> Year {
        crate::world::PolityWorld::year(self)
    }
    fn advance(&mut self, years: f64) -> Result<(), SocietyFault> {
        crate::world::PolityWorld::advance(self, years)
            .map_err(|e| SocietyFault::Polity(e.to_string()))
    }
    fn state_of(&self, cell: CellId) -> Option<u32> {
        crate::world::PolityWorld::state_of(self, cell.0)
    }
    fn states(&self, alive_only: bool) -> Vec<u32> {
        crate::world::PolityWorld::states(self, alive_only)
    }
    fn state_card(&self, id: u32) -> Result<PolityCard, SocietyFault> {
        crate::world::PolityWorld::state_card(self, id)
            .map(|c| PolityCard::from(&c))
            .map_err(|e| SocietyFault::Polity(e.to_string()))
    }
    fn settlement_guard(&self, site: SiteId) -> Result<u64, SocietyFault> {
        let i = self
            .settlement_at(site)
            .ok_or(SocietyFault::UnknownSettlement)?;
        crate::world::PolityWorld::settlement(self, i)
            .map(|v| v.card.guard)
            .map_err(|e| SocietyFault::Polity(e.to_string()))
    }
    fn events_for(
        &self,
        place: PolityPlace,
        t0: f64,
        t1: f64,
    ) -> Result<Vec<PEvent>, SocietyFault> {
        use crate::world::PolityError;
        crate::world::PolityWorld::events_for(self, place, t0, t1).map_err(|e| match e {
            PolityError::UnknownSettlement(_) => SocietyFault::UnknownSettlement,
            e => SocietyFault::Polity(e.to_string()),
        })
    }
    fn ledger(&self, id: u32, year: Year) -> Option<LedgerRow> {
        crate::world::PolityWorld::ledger(self, id, year)
    }
}

impl Society for SocietyEngine {
    fn political_map(
        &self,
        w: &SocietyWorld<'_>,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<(PoliticalMap, MapLore), SocietyFault> {
        Ok(self.political_map_in(w.tech, w.planet, w.conditions, w.biosphere, year, gifts)?)
    }

    fn genesis_home(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        year: CosmicYear,
        site_ok: Option<&dyn Fn(f64, f64) -> bool>,
    ) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyFault> {
        Ok(self.genesis_home_in(
            w.tech,
            w.planet,
            w.conditions,
            w.biosphere,
            spec,
            year,
            site_ok,
        )?)
    }

    fn scene_point(
        &self,
        planet: &dyn PlanetHandle,
        m: &PoliticalMap,
        q: &PlaceQuery,
    ) -> Result<ScenePoint, SocietyFault> {
        Ok(self.try_scene_point(planet, m, q)?)
    }

    fn genesis_map(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        home_year: CosmicYear,
        year: CosmicYear,
    ) -> Result<(PoliticalMap, MapLore), SocietyFault> {
        Ok(self.genesis_map_in(
            w.tech,
            w.planet,
            w.conditions,
            w.biosphere,
            spec,
            home_year,
            year,
        )?)
    }

    /// \[NEW\] Without making a name: a yearly walk over centuries reads one per year.
    fn genesis_counts(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        home_year: CosmicYear,
        year: CosmicYear,
    ) -> Result<GenesisCounts, SocietyFault> {
        Ok(self
            .genesis_reading(
                w.tech,
                w.planet,
                w.conditions,
                w.biosphere,
                spec,
                home_year,
                year,
            )?
            .1
            .genesis_counts())
    }

    /// \[NEW\] (stubs:S16) From the same tech_tier query as the maps (Fixed: spec.tech, no steps).
    /// we-world turns it into the cataclysm tech epochs (p5 2.3).
    fn genesis_tech(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        home_year: CosmicYear,
        to: Year,
    ) -> Result<(TechTier, Vec<(Year, TechTier)>), SocietyFault> {
        let (world, sp) =
            self.genesis_world(w.tech, w.planet, w.conditions, w.biosphere, spec, home_year)?;
        let sp = world.species[sp].id;
        let from = home_year.0.floor() as Year;
        Ok((
            world.civ.tech_tier(sp, from),
            world.civ.tech_changes(sp, from, to),
        ))
    }

    fn point_at(
        &self,
        planet: &dyn PlanetHandle,
        m: &PoliticalMap,
        lat: f64,
        lon: f64,
    ) -> Result<ScenePoint, SocietyFault> {
        self.try_point_at(planet, m, lat, lon)
            .ok_or(SocietyFault::NoSettlement)
    }

    fn trip(
        &self,
        planet: &dyn PlanetHandle,
        m: &PoliticalMap,
        from: &ScenePoint,
        settlement: SiteId,
    ) -> Result<Trip, NoLandRoute> {
        let s = Self::settlement(m, settlement).ok_or(NoLandRoute { to: settlement })?;
        if !Self::same_landmass(planet, from.cell, s.cell) {
            return Err(NoLandRoute { to: settlement });
        }
        let km = gc_km(
            (from.lat, from.lon),
            (s.lat, s.lon),
            planet.card().radius_m / 1000.0,
        ) * RAIL_DETOUR;
        let rail = matches!(m.tech, TechTier::Industrial | TechTier::Modern);
        let kmh = if rail {
            RAIL_KMH
        } else {
            WALK_KMH * WALK_DAY_SHARE
        };
        Ok(Trip {
            km,
            minutes: (km / kmh * 60.0).ceil().clamp(1.0, f64::from(u32::MAX)) as u32,
            mode: if rail {
                TravelMode::Rail
            } else {
                TravelMode::Foot
            },
        })
    }

    fn polity(
        &self,
        w: &SocietyWorld<'_>,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<Box<dyn PolityQuery>, SocietyFault> {
        Ok(Box::new(self.polity_world_in(
            w.tech,
            w.planet,
            w.conditions,
            w.biosphere,
            year,
            gifts,
        )?))
    }

    fn genesis_polity(
        &self,
        w: &SocietyWorld<'_>,
        spec: &GenesisSpec,
        home_year: CosmicYear,
    ) -> Result<Box<dyn PolityQuery>, SocietyFault> {
        Ok(Box::new(self.genesis_polity_in(
            w.tech,
            w.planet,
            w.conditions,
            w.biosphere,
            spec,
            home_year,
        )?))
    }

    fn coexistence(
        &self,
        w: &SocietyWorld<'_>,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<Coexistence, SocietyFault> {
        Ok(self.coexistence_in(w.tech, w.planet, w.conditions, w.biosphere, year, gifts)?)
    }
}

/// Seed of the stream that places things inside a settlement (roads, markets) - reserved for we-links.
pub fn place_stream(seed: u64, site: SiteId) -> we_core::rng::Stream {
    stream(seed, DOM_PLACE).sub(site)
}
