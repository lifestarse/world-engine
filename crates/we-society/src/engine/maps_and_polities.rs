//! Builds political maps, species coexistence and polity worlds for a year, for ordinary and genesis worlds, and checks the year's history.

use super::*;

impl SocietyEngine {
    /// F.2 assemble.
    pub(super) fn assemble(
        &self,
        w: &World,
        year: CosmicYear,
        r: &Reading,
    ) -> (PoliticalMap, MapLore) {
        let (geo, hist) = (&r.geo, &r.hist);
        let t = tech(geo.tier);
        let Count {
            total,
            people,
            provinces: province_people,
            states,
            urban,
            capital_of,
            species: rows,
        } = r.count(w);
        // Records. The seed is `name_seed` of the world.
        let seed = w.planet.seed.0 ^ w.seed;
        let mut lore = MapLore {
            history: hist.print.hex(),
            origin: Some(r.origin),
            space: r.space.clone(),
            ..Default::default()
        };
        let mut settlements = Vec::with_capacity(geo.sites.len());
        for (i, st) in geo.sites.iter().enumerate() {
            let id = r.site_id(i);
            let lang = geo.provs[st.prov as usize].lang;
            let tier = if total == 0 {
                "empty"
            } else if capital_of.contains_key(&(i as u32)) {
                "capital"
            } else {
                tier_of(urban[i]).key()
            };
            lore.site_reasons.insert(id, st.reasons.clone());
            let (lat, lon) = st.lat_lon(&w.surface, w.seed);
            settlements.push(Settlement {
                settlement_id: id,
                name: self.name(seed, lang, NameKind::Place, NameKey::site(id), || {
                    format!("S{}-{}", st.cell, st.slot)
                }),
                tier: tier_key(tier),
                lat,
                lon,
                cell: CellId(st.cell),
                population: people[i],
                urban: urban[i],
                rural: people[i] - urban[i],
                species: w
                    .species
                    .iter()
                    .enumerate()
                    .map(|(j, sp)| SpeciesCount {
                        species_id: sp.id,
                        people: rows[i][j],
                    })
                    .collect(),
                province_id: ProvinceId(st.prov),
                country_id: r.owner(total, st.prov as usize),
                is_port: st
                    .reasons
                    .iter()
                    .any(|r| matches!(r, Reason::Harbor | Reason::Coast)),
            });
        }
        let mut provinces = Vec::with_capacity(geo.provs.len());
        for (p, pr) in geo.provs.iter().enumerate() {
            let mut ids: Vec<u32> = pr.sites.clone();
            ids.sort_unstable();
            provinces.push(Province {
                province_id: ProvinceId(p as u32),
                name: self.name(
                    seed,
                    pr.lang,
                    NameKind::Province,
                    NameKey::province(ProvinceId(p as u32)),
                    || format!("P{p}"),
                ),
                country_id: r.owner(total, p),
                population: province_people[p],
                settlement_ids: ids.iter().map(|i| r.site_id(*i as usize)).collect(),
            });
            lore.prov_lang.push(pr.lang);
            lore.prov_faith.push(hist.prov[p].fa);
            lore.prov_kin.push(hist.prov[p].kin);
        }
        let mut countries = Vec::with_capacity(states.len());
        for (sid, population) in states {
            let st = &hist.states[sid as usize];
            let id = PolityId(sid);
            let lang = geo.provs[st.cap as usize].lang;
            countries.push(Country {
                country_id: id,
                name: self.name(seed, lang, NameKind::State, NameKey::state(id), || {
                    format!("C{sid}")
                }),
                capital_id: r.capital(sid),
                population,
                province_ids: st.mem.iter().map(|p| ProvinceId(*p)).collect(),
            });
            lore.states.insert(
                id,
                StateLore {
                    level: st.level,
                    law: st.law,
                    house: st.house,
                    faith: st.faith,
                    founded: st.founded,
                    capital_province: ProvinceId(st.cap),
                    at_war_with: (st.war_t >= 0).then_some(PolityId(st.war_t as u32)),
                    army_share: t.army,
                },
            );
        }
        let by_species = w
            .species
            .iter()
            .enumerate()
            .map(|(j, sp)| SpeciesCount {
                species_id: sp.id,
                people: rows.iter().map(|r| r[j]).sum(),
            })
            .collect();
        // s04b F.2: people in provinces no living country holds (none in a part A history unless its owner
        // died out; computed rather than assumed so the identity population = countries + unclaimed holds).
        let claimed: u64 = countries.iter().map(|c| c.population).sum();
        let unclaimed_population = total.saturating_sub(claimed);
        let map = PoliticalMap {
            planet: w.planet.clone(),
            year,
            tech: geo.tier,
            population: total,
            civ_population: total,
            unclaimed_population,
            by_species,
            countries,
            provinces,
            settlements,
        };
        (map, lore)
    }

    pub(super) fn map_of(
        &self,
        w: &World,
        year: CosmicYear,
        anchor_from: Year,
    ) -> Result<(PoliticalMap, MapLore), SocietyError> {
        self.map_with(w, year, anchor_from, None)
    }

    /// s04b F.4 step 2 population anchor for a Modern genesis world: total = round(8.2e9 x land_km2 /
    /// 1.49e8) (Earth 2026 density on land) at the home year, and total x pop(year) / pop(home_year) at
    /// any other year so the same history follows. Other tiers keep the Emergent capacity (the \[NEW\]
    /// generalisation of the spec).
    pub(super) fn genesis_total(
        &self,
        w: &World,
        geo: &PolityGeo,
        gk: &str,
        lead: SpeciesId,
        home: Year,
        year: Year,
    ) -> u64 {
        let s = &w.surface;
        let land_km2 = math::sum_neumaier(
            (0..s.n)
                .filter(|i| !s.sea[*i])
                .map(|i| s.area_km2 * s.frac[i]),
        );
        let total = math::round_half_even(MODERN_PEOPLE * land_km2 / MODERN_LAND_KM2);
        let anchor = self.origin(w, lead, home).start;
        let p_home = self.people_at_home(w, gk, geo, lead, anchor, home.max(anchor));
        let p_now = self
            .history(w, gk, geo, lead, anchor, year.max(anchor))
            .people();
        if p_home > 0.0 {
            math::round_half_even(total * p_now / p_home).max(0.0) as u64
        } else {
            total as u64
        }
    }

    /// The people of the history started at 'anchor' at the home year, remembered per run.
    pub(super) fn people_at_home(
        &self,
        w: &World,
        gk: &str,
        geo: &PolityGeo,
        lead: SpeciesId,
        anchor: Year,
        home: Year,
    ) -> f64 {
        let k = format!("{gk}|{anchor}|{:?}|{home}", w.civ.mode);
        if let Some(p) = lock(&self.home_people).get(&k) {
            return *p;
        }
        let p = self.history(w, gk, geo, lead, anchor, home).people();
        lock(&self.home_people).insert(k, p);
        p
    }

    /// The map of 'w' at 'year'. 'genesis' is the genesis species (index in the world's species) when 'w'
    /// is a genesis world: that species leads the map in every year, so its tier, grid and history are
    /// the ones 'genesis_world' checked. None: the lead species of the year.
    pub(super) fn map_with(
        &self,
        w: &World,
        year: CosmicYear,
        anchor_from: Year,
        genesis: Option<usize>,
    ) -> Result<(PoliticalMap, MapLore), SocietyError> {
        Ok(self.assemble(w, year, &self.reading(w, year, anchor_from, genesis)?))
    }

    /// The history, the grid and the total behind the map of 'year' (map_with's arguments).
    pub(super) fn reading(
        &self,
        w: &World,
        year: CosmicYear,
        anchor_from: Year,
        genesis: Option<usize>,
    ) -> Result<Reading, SocietyError> {
        if !year.0.is_finite() || year.0 < 0.0 {
            return Err(SocietyError::BadYear);
        }
        let y = year.0.floor() as Year;
        self.check_history(w, y)?;
        let lead = genesis.unwrap_or_else(|| self.lead(w, y));
        let sp = &w.species[lead];
        let tier = w.civ.tech_tier(sp.id, y);
        let (gk, geo) = self.geo(w, sp, tier);
        if !geo.has_sites() {
            return Err(SocietyError::NoSites);
        }
        let origin = self.origin(w, sp.id, anchor_from);
        let anchor = origin.start;
        let hist = self.history(w, &gk, &geo, sp.id, anchor, y.max(anchor));
        let scripted_total = w
            .civ
            .civ_fill(year.0)
            .map(|f| civ_people(f, geo.sum_ks, tier))
            .or_else(|| {
                (genesis.is_some() && tier == TechTier::Modern)
                    .then(|| self.genesis_total(w, &geo, &gk, sp.id, anchor_from, y))
            });
        Ok(Reading {
            lead,
            geo,
            hist,
            scripted_total,
            origin,
            space: space_lore(w, y),
        })
    }

    /// s04 A.3.10 HistoryUnavailable cases (Chronicle mode only; Fixed and Schedule are Emergent and need
    /// no chronicle). \[NEW\] the window [year - 1000, year] may cross an epoch boundary: the run reads
    /// each epoch's chronicle in turn (a new epoch restarts the run, see origin).
    pub(super) fn check_history(&self, w: &World, y: Year) -> Result<(), SocietyError> {
        if !matches!(w.civ.mode, CivMode::Chronicle { .. }) {
            return Ok(());
        }
        if w.civ.world.minds_from.is_none() {
            return Err(SocietyError::HistoryUnavailable("the planet has no minds"));
        }
        let Some((e, _)) = w.civ.epoch_of(y as f64) else {
            return Err(SocietyError::HistoryUnavailable(
                "the year lies outside the mind window",
            ));
        };
        let Some(ch) = w.civ.chronicle(e) else {
            return Err(SocietyError::HistoryUnavailable(
                "no chronicle for the epoch",
            ));
        };
        // No lead species: every share is zero (the sapient species died out) or none is valid.
        if !w.shares.iter().any(|s| s.is_finite() && *s > 0.0) {
            return Err(SocietyError::HistoryUnavailable("no lead species"));
        }
        // Series endpoints: the scripted fill at both ends of the window must be the chronicle's size there
        // (same epoch) and a finite non-negative number.
        for end in [y - WINDOW, y] {
            let Some(f) = w.civ.civ_fill(end as f64) else {
                return Err(SocietyError::HistoryUnavailable(
                    "series endpoints differ from the civilisation state",
                ));
            };
            let expect = match w.civ.epoch_of(end as f64) {
                Some((e2, start)) if e2 == e => ch.size((end as f64 - start).clamp(0.0, ch.span)),
                Some((e2, start)) => w
                    .civ
                    .chronicle(e2)
                    .map_or(0.0, |c| c.size((end as f64 - start).clamp(0.0, c.span))),
                None => 0.0,
            };
            if !f.is_finite() || f < 0.0 || (f - expect).abs() > 1e-9 * expect.abs().max(1.0) {
                return Err(SocietyError::HistoryUnavailable(
                    "series endpoints differ from the civilisation state",
                ));
            }
        }
        Ok(())
    }

    /// \[NEW\] s04 8.9: every sapient species with settlement sites gets its own PolityGeo (at its own
    /// tech tier) and its own part A history on the shared cell grid; contact edges join provinces of
    /// different species that share or neighbour cells. The port map keeps showing the lead species'
    /// polities (other species are counted in its settlements by affinity).
    pub fn try_coexistence(
        &self,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<crate::coexist::Coexistence, SocietyError> {
        self.coexistence_in(&self.tech, h, c, b, year, gifts)
    }

    pub(super) fn coexistence_in(
        &self,
        tech: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<crate::coexist::Coexistence, SocietyError> {
        if b.genesis {
            return Err(SocietyError::GenesisBiosphere);
        }
        if !year.0.is_finite() || year.0 < 0.0 {
            return Err(SocietyError::BadYear);
        }
        let w = self.world(tech, h, c, b, Self::mode(tech, gifts)?)?;
        let y = year.0.floor() as Year;
        self.check_history(&w, y)?;
        let mut species = Vec::new();
        let mut geos: Vec<Option<Arc<PolityGeo>>> = Vec::new();
        for i in w.civ.world.lead_order() {
            let sp = &w.species[i];
            let tier = w.civ.tech_tier(sp.id, y);
            let (gk, geo) = self.geo(&w, sp, tier);
            let (states, people, history) = if geo.has_sites() {
                let anchor = self.origin(&w, sp.id, y).start;
                let hist = self.history(&w, &gk, &geo, sp.id, anchor, y.max(anchor));
                (hist.alive().count() as u32, hist.people(), hist.print.hex())
            } else {
                (0, 0.0, String::new())
            };
            species.push(crate::coexist::SpeciesPolity {
                species_id: sp.id,
                tier,
                provinces: geo.provs.len() as u32,
                sites: geo.sites.len() as u32,
                states,
                people,
                history,
            });
            geos.push(geo.has_sites().then_some(geo));
        }
        let refs: Vec<Option<&PolityGeo>> = geos.iter().map(|g| g.as_deref()).collect();
        let contacts = crate::coexist::contacts(&w.surface, &refs);
        Ok(crate::coexist::Coexistence {
            year: y,
            species,
            contacts,
        })
    }

    /// political_map with its lore; errors instead of an empty map.
    pub fn try_political_map(
        &self,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<(PoliticalMap, MapLore), SocietyError> {
        self.political_map_in(&self.tech, h, c, b, year, gifts)
    }

    pub(super) fn political_map_in(
        &self,
        tech: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<(PoliticalMap, MapLore), SocietyError> {
        if b.genesis {
            return Err(SocietyError::GenesisBiosphere);
        }
        let w = self.world(tech, h, c, b, Self::mode(tech, gifts)?)?;
        self.map_of(&w, year, year.0.max(0.0).floor() as Year)
    }

    /// The yearly polity simulator of s04 B.3-B.4 grafted onto the part A history (s04 8.1): ownership,
    /// capitals and settlement people at 'year' come from the history the map is built from, and the
    /// returned world runs on from there with the full state model (economy, diplomacy, rulers).
    pub fn try_polity_world(
        &self,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<crate::world::PolityWorld, SocietyError> {
        self.polity_world_in(&self.tech, h, c, b, year, gifts)
    }

    pub(super) fn polity_world_in(
        &self,
        tech: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        year: CosmicYear,
        gifts: &[GiftKey],
    ) -> Result<crate::world::PolityWorld, SocietyError> {
        if b.genesis {
            return Err(SocietyError::GenesisBiosphere);
        }
        if !year.0.is_finite() || year.0 < 0.0 {
            return Err(SocietyError::BadYear);
        }
        let w = self.world(tech, h, c, b, Self::mode(tech, gifts)?)?;
        let y = year.0.floor() as Year;
        self.check_history(&w, y)?;
        self.polity_of(&w, y, self.lead(&w, y), None)
    }

    /// The polity simulator grafted onto the history of 'w' at year 'y' (see try_polity_world) for the
    /// species 'lead' (index in the world's species), the one the map of that year is built on. 'people'
    /// replaces the history's settlement people (same order as the geo sites), e.g. a genesis map's
    /// anchored populations.
    pub(super) fn polity_of(
        &self,
        w: &World,
        y: Year,
        lead: usize,
        people: Option<Vec<f64>>,
    ) -> Result<crate::world::PolityWorld, SocietyError> {
        let sp = &w.species[lead];
        let tier = w.civ.tech_tier(sp.id, y);
        let (gk, geo) = self.geo(w, sp, tier);
        if !geo.has_sites() {
            return Err(SocietyError::NoSites);
        }
        let anchor = self.origin(w, sp.id, y).start;
        let hist = self.history(w, &gk, &geo, sp.id, anchor, y.max(anchor));
        let owners: Vec<Option<u32>> = hist
            .prov
            .iter()
            .map(|p| {
                Some(p.owner).filter(|o| hist.states.get(*o as usize).is_some_and(|s| s.alive))
            })
            .collect();
        let caps: BTreeMap<u32, u32> = hist
            .alive()
            .map(|s| (s, hist.states[s as usize].cap))
            .collect();
        let cfg = crate::polity::SimConfig::new(&geo, &w.surface, sp, w.seed, y);
        let people = people
            .filter(|p| p.len() == geo.sites.len())
            .unwrap_or_else(|| hist.settlement_people());
        let sim = crate::polity::PolitySim::from_owners(
            geo.clone(),
            cfg,
            y,
            &owners,
            &caps,
            Some(&people),
        );
        Ok(crate::world::PolityWorld::new(sim))
    }

    /// \[NEW\] (requests we-world 3) the polity world of a genesis world: the same genesis world, history and
    /// population anchor as try_genesis_map at 'home_year' (settlement people are the genesis map's), run
    /// on with the full state model (army, treasury, wars, alliances, laws). A genesis biosphere is
    /// allowed here, unlike try_polity_world. Map country ids are history labels; find a map place's
    /// state with PolityWorld::state_of(cell).
    pub fn try_genesis_polity(
        &self,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        home_year: CosmicYear,
    ) -> Result<crate::world::PolityWorld, SocietyError> {
        self.genesis_polity_in(&self.tech, h, c, b, spec, home_year)
    }

    pub(super) fn genesis_polity_in(
        &self,
        tech: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        home_year: CosmicYear,
    ) -> Result<crate::world::PolityWorld, SocietyError> {
        let (w, sp) = self.genesis_world(tech, h, c, b, spec, home_year)?;
        let y = home_year.0.floor() as Year;
        let (map, _) = self.map_with(&w, home_year, y, Some(sp))?;
        let people: Vec<f64> = map
            .settlements
            .iter()
            .map(|s| s.population as f64)
            .collect();
        self.polity_of(&w, y, sp, Some(people))
    }

    /// The civilisation mode of the genesis world (s04b C.5). Schedule and Chronicle: the configured
    /// mode itself, so the tech_tier query stays the single tier source and a genesis map read at another
    /// year follows the configured tier changes. Fixed: spec.tech is the owner's explicit choice for the
    /// genesis world and overrides the fixed tier (Python first_home builds at spec.tech directly) \[NEW\].
    pub(super) fn genesis_mode(
        tech: &TechConfig,
        spec: &GenesisSpec,
    ) -> Result<CivMode, SocietyError> {
        match tech {
            TechConfig::Fixed(_) => Ok(CivMode::Fixed(spec.tech)),
            _ => Self::mode(tech, &[]),
        }
    }

    /// The genesis world and the index of its genesis species (`GenesisSpec::wanted_species`, else the
    /// lead one of those that live on land at the tier the spec asks for, else the lead species of the maps). That one species leads the home map, the map at another year, the polity
    /// world and the tech timeline (s04b F.4 step 1), also where another species outweighs it.
    ///
    /// s04b C.5 rule 6: the genesis year must satisfy tech_tier(species, year) == spec.tech in every mode
    /// (the fire cap included); in Chronicle mode the genesis search walks years upstream (w1) until it
    /// does. \[NEW\] A species without fire on this planet never does: `TechByFire` says so and why.
    pub(super) fn genesis_world(
        &self,
        tech: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        home_year: CosmicYear,
    ) -> Result<(World, usize), SocietyError> {
        if !home_year.0.is_finite() || home_year.0 < 0.0 {
            return Err(SocietyError::BadYear);
        }
        let y = home_year.0.floor() as Year;
        let w = self.world(tech, h, c, b, Self::genesis_mode(tech, spec)?)?;
        let sp = match spec.wanted_species() {
            Some(id) => w
                .species
                .iter()
                .position(|s| s.id == id)
                .ok_or(SocietyError::SpeciesMissing)?,
            None => self.lead_at(&w, y, spec.tech),
        };
        let have = w.civ.tech_tier(w.species[sp].id, y);
        if have != spec.tech {
            let s = &w.species[sp];
            if spec.tech != TechTier::Neolithic && !w.civ.fire_ok(s.id) {
                let why = if s.habitat == Habitat::Water {
                    FireLimit::WaterHabitat
                } else if !s.fire {
                    FireLimit::NoFire
                } else {
                    FireLimit::ThinOxygen
                };
                return Err(SocietyError::TechByFire {
                    species: s.id,
                    want: spec.tech,
                    have,
                    why,
                });
            }
            return Err(SocietyError::TechMismatch {
                want: spec.tech,
                have,
            });
        }
        Ok((w, sp))
    }

    /// genesis_map: the same history as the home map, read at another year.
    pub fn try_genesis_map(
        &self,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        home_year: CosmicYear,
        year: CosmicYear,
    ) -> Result<(PoliticalMap, MapLore), SocietyError> {
        self.genesis_map_in(&self.tech, h, c, b, spec, home_year, year)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn genesis_map_in(
        &self,
        tech: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        home_year: CosmicYear,
        year: CosmicYear,
    ) -> Result<(PoliticalMap, MapLore), SocietyError> {
        let (w, r) = self.genesis_reading(tech, h, c, b, spec, home_year, year)?;
        Ok(self.assemble(&w, year, &r))
    }

    /// The genesis world and its history, started for the home year and read at 'year': the source of
    /// both the genesis map and its nameless counts.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn genesis_reading(
        &self,
        tech: &TechConfig,
        h: &dyn PlanetHandle,
        c: &PlanetConditions,
        b: &Biosphere,
        spec: &GenesisSpec,
        home_year: CosmicYear,
        year: CosmicYear,
    ) -> Result<(World, Reading), SocietyError> {
        let (w, sp) = self.genesis_world(tech, h, c, b, spec, home_year)?;
        let r = self.reading(&w, year, home_year.0.floor() as Year, Some(sp))?;
        Ok((w, r))
    }
}
