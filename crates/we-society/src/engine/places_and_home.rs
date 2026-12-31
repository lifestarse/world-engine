//! Scene points in and around settlements, the choice of the genesis home, the society and polity ports, and the place random stream.

use super::*;

impl SocietyEngine {
    pub(super) fn rural_here(s: &Settlement, round_km2: f64) -> u64 {
        let density = s.rural as f64 / round_km2.max(1e-9);
        // Wilderness is where the reach of a spot holds nobody.
        s.rural
            .min(RURAL_MAX_PEOPLE)
            .min(math::round_half_even(density * RURAL_REACH_KM2) as u64)
    }

    pub(super) fn point(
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
    pub(super) fn settle(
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

    pub(super) fn same_landmass(h: &dyn PlanetHandle, a: CellId, b: CellId) -> bool {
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

    /// \[NEW\] The choice of the species of the home: the wanted one, else the lead species of the maps. Persons live on
    /// land: when nobody named a species and the lead one has no home there, the next species of the lead order with
    /// the asked tier and a home is taken, and `MapLore.species` names it: name it in the spec of every later query.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn genesis_home_in(
        &self,
        cfg: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        year: CosmicYear,
        head: &dyn Fn(&SpeciesProfile) -> Result<HeadFacts, String>,
        test: Option<&HomeTest<'_>>,
    ) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyError> {
        let none = match self.genesis_home_of(cfg, h, c, b, spec, year, head, test) {
            Err(e @ (SocietyError::NoLandHome { .. } | SocietyError::NoHome))
                if spec.wanted_species().is_none() =>
            {
                e
            }
            // A home, or a refusal no other species may mend (a tier).
            got => return got,
        };
        let (w, lead) = self.genesis_world(cfg, h, c, b, spec, year)?;
        let y = year.0.floor() as Year;
        for i in w.civ.world.lead_order() {
            let id = w.species[i].id;
            let tier = w.civ.tech_tier(id, y);
            if i == lead || tier != spec.tier() || !self.geo(&w, &w.species[i], y).1.has_sites() {
                continue;
            }
            let asked = GenesisSpec {
                species: Some(id),
                ..spec.clone()
            };
            match self.genesis_home_of(cfg, h, c, b, &asked, year, head, test) {
                Err(SocietyError::NoLandHome { .. } | SocietyError::NoHome) => {}
                got => return got,
            }
        }
        // The reason of the lead species.
        Err(none)
    }

    /// The home of the genesis species of 'spec', for the head the caller makes of that species ('head').
    ///
    /// \[NEW\] The map leaves out the cells whose worst spells kill the species (`geo::ClimateTest`); the caller asks
    /// the same bodies once more about the real year and the very spot, and knows the water ('test'). No place is a home whose
    /// land feeds a head less than its need (`Reading::fed`). The first settlement
    /// in draw order that passes for `test.days` days is the home; `MapLore.home_days` has its days. A relative lives in
    /// a town of the map that passes the same test, the next one where the drawn one does not, or at home. The harbour of
    /// the map is a sea cell beside this one: the trades of the water open only where 'test.water' finds water.
    #[allow(clippy::too_many_arguments)]
    fn genesis_home_of(
        &self,
        cfg: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        year: CosmicYear,
        head: &dyn Fn(&SpeciesProfile) -> Result<HeadFacts, String>,
        test: Option<&HomeTest<'_>>,
    ) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyError> {
        let (w, sp) = self.genesis_world(cfg, h, c, b, spec, year)?;
        let species = w.species[sp].id;
        let profile = b
            .species
            .iter()
            .find(|p| p.species_id == species)
            .ok_or(SocietyError::SpeciesMissing)?;
        let facts = head(profile).map_err(SocietyError::Head)?;
        let read = self.reading(&w, year, year.0.floor() as Year, Some(sp))?;
        let (map, mut lore) = self.assemble(&w, year, &read);
        lore.species = Some(species);
        // Nobody settles where the land does not feed those who are there: the count that says how many live says this too.
        let hungry: BTreeSet<SiteId> = (map.settlements.iter().enumerate())
            .filter(|(i, s)| read.fed(*i, s.population).is_some_and(|fed| fed < 1.0))
            .map(|(_, s)| s.settlement_id)
            .collect();
        let feeds = |s: &Settlement| !hungry.contains(&s.settlement_id);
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
                    && feeds(s)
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
        if order.is_empty() {
            return Err(SocietyError::NoLandHome {
                species,
                water: w.species[sp].habitat == Habitat::Water,
            });
        }
        // A dry spot of the settlement with people around it.
        let spot = |s: &Settlement| -> Option<ScenePoint> {
            let share = if s.population == 0 {
                0.0
            } else {
                s.urban as f64 / s.population as f64
            };
            (0..24u32).find_map(|k| {
                let u = st.unit(("spot", s.settlement_id, k)).min(0.999_999);
                let roll = if in_town {
                    u * share
                } else {
                    share + u * (1.0 - share)
                };
                let p = self
                    .try_scene_point(
                        h,
                        &map,
                        &PlaceQuery {
                            settlement_id: s.settlement_id,
                            roll: roll.min(0.999_999_9),
                        },
                    )
                    .ok()?;
                let at = self.try_point_at(h, &map, p.lat, p.lon)?;
                (at.settlement_id == s.settlement_id
                    && at.is_land
                    && at.local_people > 0
                    && h.sample(at.lat, at.lon).river_q_m3s.is_none())
                .then_some(at)
            })
        };
        // The map has left out the deadly cells, so the first place passes but for a rare year or spot.
        let mut found: Option<(Option<u32>, &Settlement, ScenePoint)> = None;
        for (_, s) in order.iter().take(HOME_TRIES) {
            let days = match test {
                Some(t) => match (t.lived)(profile, s.lat, s.lon) {
                    Some(d) if d >= t.days => Some(d),
                    _ => continue,
                },
                None => None,
            };
            if let Some(at) = spot(s) {
                found = Some((days, *s, at));
                break;
            }
        }
        let (home_days, home, point) = found.ok_or(SocietyError::NoHome)?;
        lore.home_days = home_days;
        // Neighbour settlements for relatives.
        let r_km = h.card().radius_m / 1000.0;
        let mut near: Vec<&Settlement> = Vec::new();
        let mut coords: BTreeSet<(u64, u64)> = [(home.lat.to_bits(), home.lon.to_bits())]
            .into_iter()
            .collect();
        let mut cand: Vec<&Settlement> = map
            .settlements
            .iter()
            .filter(|s| {
                s.population > 0 && has(s) && feeds(s) && s.settlement_id != home.settlement_id
            })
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
        // The reasons that open a trade at a settlement; 'lore' keeps those of the map.
        let open = |s: &Settlement| -> Result<Vec<Reason>, SocietyError> {
            let r = lore
                .site_reasons
                .get(&s.settlement_id)
                .ok_or(SocietyError::UnknownSettlement)?;
            Ok(match test {
                Some(t) => crate::household::open_reasons(r, (t.water)(s.lat, s.lon)),
                None => r.clone(),
            })
        };
        let reasons = open(home)?;
        let ground = crate::geo::ground_at(h, home.lat, home.lon, &reasons);
        let details = crate::household::Household::draw(&crate::household::HomeInput {
            seed,
            tier: map.tech,
            in_town,
            capital: home.tier.as_str() == "capital",
            rank: tier_of(home.urban).rank(),
            reasons: &reasons,
            near: near.len(),
            country: home.country_id.map_or(0, |c| c.0),
            t_mean_c: point.t_mean_c,
            head: facts,
            ground: &ground,
        })?;
        // Whoever has a name lives where the bodies live through whole years, not only through the spells of the map.
        let mut asked: BTreeMap<usize, bool> = BTreeMap::new();
        let mut lives = |k: usize| {
            let (Some(t), Some(s)) = (test, near.get(k)) else {
                return true;
            };
            *asked
                .entry(k)
                .or_insert_with(|| (t.lived)(profile, s.lat, s.lon).is_some_and(|d| d >= t.days))
        };
        let towns: Vec<&Settlement> = (details.people.iter())
            .map(|p| {
                let from = p.away?;
                let k = (0..near.len())
                    .map(|i| (from + i) % near.len())
                    .find(|k| lives(*k))?;
                near.get(k).copied()
            })
            .map(|s| s.unwrap_or(home))
            .collect();
        let speech = Speech::of(name_seed(c, b).0, &lore.told.tongues);
        let tier = map.tech.index() as u8;
        let mut people: Vec<KnownPerson> = details
            .people
            .iter()
            .zip(towns)
            .enumerate()
            .map(|(i, (p, at))| {
                let id: PersonId = we_core::id::derive_id(st, ("person", i as u32, p.relation));
                let sex = crate::household::person_sex(seed, p.relation, id);
                // The household's side of the town wall at home; elsewhere a draw by the townspeople of the settlement.
                let town = if p.away.is_some() {
                    st.unit(("in-town", id)) < at.urban as f64 / at.population.max(1) as f64
                } else {
                    in_town
                };
                let occupation = if details.holder == Some(i) {
                    // The parent who holds the home: the job of the household is his.
                    Some(pack_key(&details.occupation)?)
                } else if p.kin.is_some_and(|k| !k.works) {
                    None
                } else if p.kin.is_some() && p.away.is_none() {
                    // A trade is learned at home.
                    Some(pack_key(&details.occupation)?)
                } else if crate::household::known_person_works(p.relation) {
                    // The job rows open where the person lives.
                    let (reasons, ground) = if p.away.is_some() {
                        let r = open(at)?;
                        let g = crate::geo::ground_at(h, at.lat, at.lon, &r);
                        (r, g)
                    } else {
                        (reasons.clone(), ground.clone())
                    };
                    let place = crate::household::JobSite {
                        tier,
                        rank: tier_of(at.urban).rank(),
                        in_town: town,
                        reasons: &reasons,
                        ground: &ground,
                    };
                    let job = if crate::household::works_with_head(p.relation) {
                        // Always at home, so these are the rows the head's own job was drawn from.
                        crate::household::coworker_job(seed, id, &place, &details.workplace)?
                    } else {
                        crate::household::person_job(seed, id, &place)?
                    };
                    Some(pack_key(&job)?)
                } else {
                    None
                };
                Ok(KnownPerson {
                    person_id: id,
                    name: self.person_name(&speech, lang, id, sex).unwrap_or_default(),
                    relation: RelationKey::new(p.relation)
                        .unwrap_or_else(|_| unreachable!("static relation key")),
                    settlement_id: at.settlement_id,
                    city: at.name.clone(),
                    sex: Some(sex),
                    occupation,
                    in_town: town,
                    age_years: p.kin.map(|k| k.age_years),
                    lives_in: p.kin.map(|k| k.lives_in),
                    mother: None,
                    father: None,
                })
            })
            .collect::<Result<Vec<_>, SocietyError>>()?;
        let street = self
            .name(
                &speech,
                lang,
                NameKind::Street,
                NameKey::raw(&format!("street:{}:{}", home.cell.0, details.street)),
            )
            .unwrap_or_else(|| "a street without a name".to_string());
        let address = match details.flat {
            Some(f) => format!("{street} {}-{f}", details.house),
            None => format!("{street} {}", details.house),
        };
        let holder = details.holder.map(|i| people[i].person_id);
        // The kin by their numbers in the count of the generations, with the people of their houses.
        let mut ids: BTreeMap<u32, PersonId> = BTreeMap::new();
        for (p, known) in details.people.iter().zip(&people) {
            if let Some(k) = p.kin {
                ids.entry(k.id).or_insert(known.person_id);
            }
        }
        for (relation, _, k) in details.houses.iter().flat_map(|h| &h.members) {
            ids.entry(k.id)
                .or_insert_with(|| we_core::id::derive_id(st, ("kin", k.id, *relation)));
        }
        let of = |x: Option<u32>| ids.get(&x?).copied();
        for (p, known) in details.people.iter().zip(&mut people) {
            if let Some(k) = p.kin {
                (known.mother, known.father) = (of(k.mother), of(k.father));
            }
        }
        let member = |(relation, sex, k): &(&'static str, Sex, KinFacts)| {
            Some(KinMember {
                person_id: of(Some(k.id))?,
                relation: RelationKey::new(*relation).ok()?,
                sex: *sex,
                age_years: k.age_years,
                works: k.works,
                mother: of(k.mother),
                father: of(k.father),
            })
        };
        let houses = details.houses.iter().map(|h| KinHouse {
            land: h.land,
            store: h.store,
            members: h.members.iter().filter_map(member).collect(),
        });
        let houses: Vec<KinHouse> = houses.collect();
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
            in_town,
            holder,
            land: details.land,
            store: details.store,
            houses,
        };
        Ok((map, setup, lore))
    }

    // ------------------------------------------------------------------ places (F.3)

    pub(super) fn settlement(m: &PoliticalMap, id: SiteId) -> Option<&Settlement> {
        m.settlements.iter().find(|s| s.settlement_id == id)
    }

    /// (free same-medium neighbour cells not occupied by another settlement, cell km2, round km2).
    pub(super) fn around(
        h: &dyn PlanetHandle,
        m: &PoliticalMap,
        s: &Settlement,
    ) -> (Vec<CellId>, f64, f64) {
        let card = h.card();
        let r_km = card.radius_m / 1000.0;
        let cell_km2 = 4.0 * std::f64::consts::PI * r_km * r_km / f64::from(card.cells.max(1));
        let own = h.cell(s.cell);
        let land = own.as_ref().is_some_and(|c| c.is_land);
        let taken: BTreeSet<CellId> = m
            .settlements
            .iter()
            .filter(|o| o.cell != s.cell)
            .map(|o| o.cell)
            .collect();
        let mut free: Vec<CellId> = own
            .map(|c| c.neighbors)
            .unwrap_or_default()
            .into_iter()
            .filter(|c| !taken.contains(c) && h.cell(*c).is_some_and(|x| x.is_land == land))
            .collect();
        free.sort();
        let round = cell_km2 * (1 + free.len()) as f64;
        (free, cell_km2, round)
    }
}

/// What the polity world says of the settlement at a site of the map.
fn at_site<T>(
    w: &crate::world::PolityWorld,
    site: SiteId,
    ask: impl Fn(&crate::world::PolityWorld, u32) -> Result<T, crate::world::PolityError>,
) -> Result<T, SocietyFault> {
    let i = w
        .settlement_at(site)
        .ok_or(SocietyFault::UnknownSettlement)?;
    ask(w, i).map_err(|e| SocietyFault::Polity(e.to_string()))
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
        at_site(self, site, crate::world::PolityWorld::settlement).map(|v| v.card.guard)
    }
    fn settlement_grain(&self, site: SiteId) -> Result<f64, SocietyFault> {
        at_site(self, site, crate::world::PolityWorld::settlement).map(|v| v.card.prices.grain)
    }
    fn feed(&mut self, input: PolityYearInput) {
        crate::world::PolityWorld::feed(self, input);
    }
    fn provinces(&self) -> Vec<ProvinceSpot> {
        self.province_spots()
    }
    fn language_of(&self, cell: CellId) -> Option<u32> {
        self.province_of(cell.0)
            .map(|p| self.sim.geo.provs[p as usize].lang)
    }
    fn settlement_facts(&self, site: SiteId) -> Result<SettlementFacts, SocietyFault> {
        let v = at_site(self, site, crate::world::PolityWorld::settlement)?;
        let faith = self.sim.geo.provs[v.province as usize].faith;
        Ok(SettlementFacts {
            iron_price: v.card.prices.iron,
            goods: self.sim.goods_index(v.province),
            faith,
            faith_kind: self.faith_kind(faith).to_string(),
        })
    }
    fn people_factor(&self, site: SiteId) -> Result<PeopleFactor, SocietyFault> {
        at_site(self, site, crate::world::PolityWorld::people_factor)
    }
    fn settlement_people(&self, site: SiteId) -> Result<SitePeople, SocietyFault> {
        at_site(self, site, crate::world::PolityWorld::settlement_people)
    }
    fn near(
        &self,
        site: SiteId,
        days: f64,
    ) -> Result<Vec<we_contracts::polity::NearSite>, SocietyFault> {
        at_site(self, site, |w, i| w.near(i, days))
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
        head: &dyn Fn(&SpeciesProfile) -> Result<HeadFacts, String>,
        test: Option<&HomeTest<'_>>,
    ) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyFault> {
        Ok(self.genesis_home_in(
            w.tech,
            w.planet,
            w.conditions,
            w.biosphere,
            spec,
            year,
            head,
            test,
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
        let (world, r) = self.genesis_reading(
            w.tech,
            w.planet,
            w.conditions,
            w.biosphere,
            spec,
            home_year,
            year,
        )?;
        Ok(r.genesis_counts(&world))
    }

    /// \[NEW\] (stubs:S16) From the same tech_tier query as the maps (Fixed: spec.tier(), no steps).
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
