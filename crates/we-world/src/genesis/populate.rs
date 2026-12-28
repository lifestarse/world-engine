//! Creates the first state of a world and the residents of each generation, with their households, names, origins and starting knowledge.

use super::*;

impl Roster {
    /// \[NEW\] The draws of household `k` with `left` persons still to place: a working head,
    /// usually a partner, children and sometimes a parent of the head. Every draw is keyed by the
    /// generation and the household number, so the same seed gives the same people.
    pub(super) fn draw(&self, k: u32, left: u32) -> Result<Vec<PersonInit>, GenesisError> {
        let site = self.site;
        let species = self.species;
        // F.5 weighted pick over the job rows of the place (the same weights `Household::draw`
        // uses for the first household's occupation).
        let rows: Vec<(&str, f64)> = self.jobs.iter().map(|(o, w)| (o.as_str(), *w)).collect();
        let job = |u: f64| -> Result<String, GenesisError> {
            we_society::household::weighted(&rows, u)
                .map(str::to_string)
                .ok_or_else(|| GenesisError::Sim(format!("no household job at tech tier {}", self.tier)))
        };
        let children_work = usize::from(self.tier) < we_contracts::genesis::TechTier::Industrial.index();
        let s = self.stream(k);
        let key = format!("{}{k}", self.key_prefix());
        let mut out = Vec::new();
        if left == 0 {
            return Ok(out);
        }
        let mut left = left;
        let head_sex = if s.unit("sex") < 0.5 {
            Sex::Female
        } else {
            Sex::Male
        };
        let head_age = head_age(s.unit("age"));
        let head_occ = job(s.unit("occ"))?;
        let mut init = PersonInit::new(format!("{key}.head"), site);
        init.relation = Some(Relation::Head);
        init.species = species;
        init.sex = Some(head_sex);
        init.age = Some(head_age);
        init.occupation = Some(head_occ.clone());
        out.push(init);
        left -= 1;
        if left > 0 && s.unit("partnered") < HH_PARTNERED {
            let age = (head_age + 10.0 * (s.unit("partner_age") - 0.5)).clamp(MOTHER_FIRST, HH_MAX_AGE);
            let mut init = PersonInit::new(format!("{key}.partner"), site);
            init.relation = Some(if head_sex == Sex::Male {
                Relation::Wife
            } else {
                Relation::Husband
            });
            init.species = species;
            init.age = Some(age);
            if s.unit("partner_works") < HH_PARTNER_WORKS {
                init.occupation = Some(job(s.unit("partner_occ"))?);
            }
            out.push(init);
            left -= 1;
            // Children at home: born inside the mother's fertile window and not yet grown.
            let mother_age = if head_sex == Sex::Female { head_age } else { age };
            let lo = (mother_age - MOTHER_LAST).max(0.0);
            let hi = (mother_age - MOTHER_FIRST).min(CHILD_LEAVES);
            let kids = if hi - lo > 0.5 {
                s.below("kids", HH_MAX_CHILDREN + 1).min(u64::from(left)) as u32
            } else {
                0
            };
            for j in 0..kids {
                let c = s.sub("kid").sub(j);
                let mut init = PersonInit::new(format!("{key}.child.{j}"), site);
                init.relation = Some(if c.unit("sex") < 0.5 {
                    Relation::Daughter
                } else {
                    Relation::Son
                });
                init.species = species;
                let age = (lo + (hi - lo) * c.unit("age")).max(0.1);
                init.age = Some(age);
                if children_work && age >= CHILD_WORK_AGE {
                    init.occupation = Some(head_occ.clone());
                }
                out.push(init);
                left -= 1;
            }
        }
        // A parent of the head lives in only while the head is young enough to have one alive.
        let elder_age = head_age + 18.0 + 12.0 * s.unit("elder_age");
        if left > 0 && s.unit("elder") < HH_ELDER && elder_age <= HH_MAX_AGE {
            let mut init = PersonInit::new(format!("{key}.elder"), site);
            init.relation = Some(if s.unit("elder_sex") < 0.5 {
                Relation::Mother
            } else {
                Relation::Father
            });
            init.species = species;
            init.age = Some(elder_age);
            out.push(init);
        }
        Ok(out)
    }

    /// The roster that fills `site` from the `epoch.base` persons who are there already up to `want`.
    pub fn plan(
        seed: WorldSeed,
        site: SiteId,
        species: Option<SpeciesId>,
        place: &JobPlace,
        epoch: RosterEpoch,
        want: u32,
    ) -> Result<Roster, GenesisError> {
        let jobs = we_society::household::HouseholdPack::builtin()
            .job_rows(place.tier, place.rank, place.in_town, &place.reasons)
            .into_iter()
            .map(|(j, w)| (j.occupation.clone(), w))
            .collect();
        let mut r = Roster {
            epoch,
            site,
            species,
            jobs,
            tier: place.tier,
            households: Vec::new(),
            seed,
        };
        let mut placed = epoch.base;
        while placed < want {
            let left = want - placed;
            let size = r.draw(r.households.len() as u32, left)?.len() as u32;
            r.households.push(RosterHousehold { left, size });
            placed += size;
        }
        Ok(r)
    }

    /// Persons of the whole roster, materialised or not.
    pub fn persons(&self) -> u32 {
        self.households.iter().map(|h| h.size).sum()
    }

    /// What the natural keys of this generation start with; the household number follows.
    pub(super) fn key_prefix(&self) -> String {
        match self.epoch.generation {
            0 => "genesis.hh.".to_string(),
            g => format!("gen.{g}.hh."),
        }
    }

    /// The draws of household `k` of this generation.
    pub(super) fn stream(&self, k: u32) -> we_core::rng::Stream {
        let s = we_core::rng::Stream::root(self.seed).domain(DOMAIN_GENESIS);
        match self.epoch.generation {
            0 => s.sub(k),
            g => s.sub("generation").sub(g).sub(k),
        }
    }

    /// Roster position of a person's household: household `i` of this generation is at `i + 1`; the
    /// genesis household, the residents of other generations and everybody else at 0.
    pub fn position(&self, natural: &str) -> u32 {
        natural
            .strip_prefix(self.key_prefix().as_str())
            .and_then(|r| r.split('.').next())
            .and_then(|k| k.parse::<u32>().ok())
            .map_or(0, |k| k.saturating_add(1))
    }

    /// Households within [`RESIDENT_WINDOW`] positions of any of the anchor positions, ascending.
    pub fn near(&self, anchors: &BTreeSet<u32>) -> Vec<usize> {
        let n = self.households.len();
        let mut out = BTreeSet::new();
        for a in anchors {
            let lo = a.saturating_sub(RESIDENT_WINDOW).max(1) as usize;
            let hi = (a.saturating_add(RESIDENT_WINDOW) as usize).min(n);
            out.extend((lo..=hi).map(|q| q - 1));
        }
        out.into_iter().collect()
    }

    /// The persons of household `i` at `epoch.at`, head first; the others name no head yet.
    pub fn members(&self, i: usize) -> Result<Vec<PersonInit>, GenesisError> {
        match self.households.get(i) {
            Some(h) => self.draw(i as u32, h.left),
            None => Ok(Vec::new()),
        }
    }
}

/// Persons of the genesis household (the head and the kin of the home record): the roster
/// starts after them.
pub(super) fn genesis_household(st: &WorldState) -> u32 {
    st.people
        .iter()
        .filter(|(_, p)| p.core.natural == "genesis.head" || p.core.natural.starts_with("genesis.kin."))
        .count() as u32
}

/// The home settlement of a world and where its household jobs come from: from the derived map
/// (tech tier, size rank of its urban population, town when urban outnumbers rural as for the
/// site state, site reasons of the map lore), or the bare spec (a rank-0 countryside site).
pub fn home_place(spec: &GenesisSpec, d: &Derived) -> Result<(SiteId, JobPlace), GenesisError> {
    match (&d.map, &d.home) {
        (Some(map), Some(home)) => {
            let s = map
                .settlements
                .iter()
                .find(|s| s.settlement_id == home.city_id)
                .ok_or_else(|| GenesisError::Sim("home settlement is not on the map".into()))?;
            let place = JobPlace {
                tier: map.tech.index() as u8,
                rank: we_society::tech::tier_of(s.urban).rank(),
                in_town: s.urban > s.rural,
                reasons: d.home_reasons.clone(),
            };
            Ok((home.city_id, place))
        }
        _ => Ok((
            BARE_SITE,
            JobPlace {
                tier: spec.tech.index() as u8,
                rank: 0,
                in_town: false,
                reasons: Vec::new(),
            },
        )),
    }
}

/// Generation 0 of the resident roster: the residents of the first instant, after the genesis
/// household in `st`.
pub fn first_epoch(d: &Derived, st: &WorldState) -> RosterEpoch {
    RosterEpoch { generation: 0, at: d.start(), base: genesis_household(st) }
}

/// \[NEW\] (goldens:G6) The generation after `prev`: it fills `site` at `now` around the residents
/// still living there. Everybody who has died by `now` must be settled as dead in `st` already.
pub fn next_epoch(prev: RosterEpoch, st: &WorldState, site: SiteId, now: Instant) -> RosterEpoch {
    RosterEpoch { generation: prev.generation + 1, at: now, base: st.residents(site).len() as u32 }
}

/// The resident roster of a world (see [`Roster`]) in `epoch`: the home settlement and its job place
/// from [`home_place`].
///
/// Known limit: the job place (tech tier, size rank, town or countryside, site reasons) is that of the
/// genesis map for every generation. In a world whose tech timeline takes a step, or whose home grows
/// into another size rank, a later generation should draw from the job rows of its own year; nothing
/// moves the tech tier of a site after genesis yet (`SiteState.tech`), so the roster does not pretend
/// to know it.
pub fn roster(seed: WorldSeed, spec: &GenesisSpec, cfg: &EngineConfig, d: &Derived, epoch: RosterEpoch) -> Result<Roster, GenesisError> {
    let (site, place) = home_place(spec, d)?;
    let want = spec.persons.clamp(1, cfg.max_genesis_persons.max(1));
    Roster::plan(seed, site, d.species, &place, epoch, want)
}

/// \[NEW\] Materialises household `i` of the roster at `now` (idempotent: persons that exist are
/// kept). Every person keeps the birth and life span it has at the start of its generation
/// (`roster.epoch.at`), so the same resident is the same whenever it is first observed; a resident
/// whose span ended before `now` died unobserved and is not created. Returns the persons added.
pub fn materialise_household(
    st: &mut WorldState,
    or: &WorldOracles,
    roster: &Roster,
    i: usize,
    now: Instant,
    events: &mut Vec<SimEvent>,
) -> Result<Vec<PersonId>, GenesisError> {
    let start = roster.epoch.at;
    let elapsed_y = now.since(start).as_minutes_floor().max(0) as f64 / we_core::time::MINUTES_PER_YEAR as f64;
    let mut head: Option<PersonId> = None;
    let mut added = Vec::new();
    for (n, mut init) in roster.members(i)?.into_iter().enumerate() {
        let pid = we_sim::det::person_id(st.seed, &init.natural);
        let rel = init.relation.unwrap_or(Relation::Acquaintance);
        let age0 = init
            .age
            .filter(|a| a.is_finite() && *a >= 0.0)
            .ok_or_else(|| GenesisError::Sim(format!("roster person {} has no age", init.natural)))?
            .min(120.0);
        let span = we_sim::life::span_of(st.seed, pid, rel, age0);
        let (born, dies) = we_sim::life::born_dies(start, age0, span);
        let exists = st.people.contains(pid);
        if !exists && dies > now {
            init.age = Some(age0 + elapsed_y);
            init.head = head.filter(|h| st.people.contains(*h));
            let (id, ev) = st
                .add_person_at(or, init, now)
                .map_err(|e| GenesisError::Sim(e.to_string()))?;
            events.extend(ev);
            if let Some(p) = st.people.get_mut(id) {
                p.core.born = born;
                p.core.dies = dies;
                if let Some(first) = p.ext.trail.first_mut() {
                    first.1 = born;
                }
            }
            added.push(id);
        }
        if n == 0 && st.people.contains(pid) {
            head = Some(pid);
        }
    }
    Ok(added)
}

/// \[NEW\] Gives every listed person without a real name one from the names generator, in the
/// language of the settlement. The map's fallback names ("N" + id digits, used when the map could
/// not name a person without a sex) are replaced too. A person the generator cannot name keeps what
/// he has and is reported as a gap (`we_sim::vital::NAME_GAP`).
pub(super) fn name_people(st: &mut WorldState, or: &WorldOracles, ids: &BTreeSet<PersonId>, events: &mut Vec<SimEvent>) {
    let todo: Vec<(PersonId, SiteId, Sex)> = st
        .people
        .iter()
        .filter(|(id, _)| ids.contains(id))
        .filter(|(_, p)| match p.core.name.as_deref() {
            None => true,
            Some(n) => n.len() > 1 && n.starts_with('N') && n[1..].bytes().all(|b| b.is_ascii_digit()),
        })
        .filter_map(|(id, p)| p.core.sex.map(|s| (id, p.core.site, s)))
        .collect();
    for (pid, site, sex) in todo {
        let (name, gap) = we_sim::vital::person_name(st, or, site, pid, sex);
        events.extend(gap);
        if let (Some(name), Some(p)) = (name, st.people.get_mut(pid)) {
            p.core.name = Some(name);
        }
    }
}

/// A row of the autobiographical seeding (s08 3.21) for any genesis person: seen, with the
/// confidence of the seeding table (`SEED_CONF`) and the importance `imp` of the row.
pub(super) fn learn(st: &mut WorldState, who: PersonId, key: &str, value: String, imp: f64, events: &mut Vec<SimEvent>) {
    let Ok(fact) = FactId::new(key) else { return };
    let at = st.now;
    if let Err(e) = st.knowledge.learn(
        ActorId::Person(who),
        Learn::new(fact, Value::Str(value), at)
            .with_conf(SEED_CONF)
            .with_imp(imp),
    ) {
        events.extend(st.gap("world.genesis.knowledge", format!("{who:?}:{e}")));
    }
}

/// Radius of the planet in km (that of the bare place without a planet), for the gravity model of origins.
pub(super) fn radius_km(d: &Derived, or: &WorldOracles) -> f64 {
    d.model
        .as_ref()
        .map_or(or.bare.radius_m / 1000.0, |m| {
            we_contracts::ports::PlanetHandle::card(&*m.surface).radius_m / 1000.0
        })
}

/// Origins (w1 3.17) and the carried items of the listed persons, in id order.
pub(super) fn origins_and_gear(st: &mut WorldState, ids: &BTreeSet<PersonId>, radius_km: f64) {
    for pid in ids {
        let origin = we_sim::origin::assign(st, *pid, radius_km);
        if let (Some(o), Some(p)) = (origin, st.people.get_mut(*pid)) {
            if p.core.origin.is_none() {
                p.core.origin = Some(o);
            }
        }
        we_sim::gear::materialize_items(st, *pid);
    }
}

/// What a person knows from the start: the rows `home.city`, `home.address` and `work.occupation`
/// of s08 3.21, under the keys and importances of `first_life_rows`.
pub(super) fn starting_knowledge(st: &mut WorldState, ids: &BTreeSet<PersonId>, events: &mut Vec<SimEvent>) {
    for pid in ids {
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
        let site_name = st.sites.get(p.core.site).and_then(|s| s.name.clone());
        let occ = p.core.occupation.clone();
        let addr = p.ext.address.as_ref().map(|a| a.to_string());
        if let Some(v) = site_name {
            learn(st, *pid, "home.city", v, 0.95, events);
        }
        if let Some(v) = addr {
            learn(st, *pid, "home.address", v, 0.85, events);
        }
        if let Some(v) = occ {
            learn(st, *pid, "work.occupation", v, 0.85, events);
        }
    }
}

/// \[NEW\] Completes residents materialised after genesis (w1 8.5) the way genesis completes its
/// persons: names, homes (nobody who already lives somewhere moves), origins, items, languages,
/// literacy and the starting knowledge. Only the new persons are touched.
pub fn settle_new(st: &mut WorldState, or: &WorldOracles, d: &Derived, new: &BTreeSet<PersonId>, events: &mut Vec<SimEvent>) {
    let now = st.now;
    name_people(st, or, new, events);
    events.extend(we_sim::homes::assign_new(st, new));
    origins_and_gear(st, new, radius_km(d, or));
    for pid in new {
        let Some(site) = st.people.get(*pid).map(|p| p.core.site) else {
            continue;
        };
        let tech_k = st.sites.get(site).and_then(|s| s.tech_k);
        let langs = we_sim::langs::langs_of(st, *pid, now);
        let lit = we_sim::langs::literacy_of(st, *pid, tech_k, now);
        if let Some(p) = st.people.get_mut(*pid) {
            p.langs = langs;
            p.literacy = lit;
        }
    }
    starting_knowledge(st, new, events);
}

/// Creates the state of the first instant (w1 3.2 steps 3-7).
pub fn populate(
    seed: WorldSeed,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    d: &Derived,
    or: &WorldOracles,
) -> Result<(WorldState, Vec<SimEvent>, GenesisInfo), GenesisError> {
    let now = d.start();
    let mut st = WorldState::new(seed, now);
    let mut events = Vec::new();
    let (home_site, head) = match (&d.model, &d.map, &d.home) {
        (Some(model), Some(map), Some(home)) => {
            st.planet = Some(model.refs.clone());
            let day_min = we_sim::time::day_minutes(
                model.sky.spin.solar_day_s.map(|s| s / 3600.0),
                model.sky.spin.star_locked,
                cfg.bare_place.day_min,
            );
            // [NEW] w1 8.9: the reference income of a settlement. The home income is the only local figure; it
            // holds in every settlement of the home country, and in another country as much of that
            // country's money (F.5). The money is drawn per country id (0 = none), as for the home.
            let bio = model.biosphere.as_ref().ok_or_else(|| GenesisError::Sim("the home planet has no biosphere".into()))?;
            let money_seed = polity_seed(&model.conditions, bio);
            let money_of = |country: Option<PolityId>| CountryMoney::of(money_seed, country.map_or(0, |c| c.0));
            let home_money = money_of(map.settlement(home.city_id).and_then(|s| s.country_id));
            let site_of = |id: SiteId, lod: Lod| -> Option<SiteState> {
                let s = map.settlements.iter().find(|s| s.settlement_id == id)?;
                let mut site = SiteState::new(id, s.lat, s.lon, now, day_min);
                site.name = Some(s.name.clone());
                site.lod = lod;
                site.population = s.population;
                site.tech = map.tech;
                site.polity = s.country_id;
                site.province = Some(s.province_id);
                site.name_lang = d.prov_lang.get(s.province_id.0 as usize).copied();
                site.urban = s.urban > s.rural;
                if home.monthly_income.0 > 0 {
                    site.ref_income = Money(home_money.income_in(home.monthly_income.0, money_of(s.country_id)));
                }
                Some(site)
            };
            let home_state = site_of(home.city_id, Lod::Active)
                .ok_or_else(|| GenesisError::Sim("home settlement is not on the map".into()))?;
            let (hlat, hlon) = (home_state.lat, home_state.lon);
            st.add_site(home_state);
            for k in &home.people {
                if let Some(s) = site_of(k.settlement_id, Lod::Background) {
                    st.add_site(s);
                }
            }
            // Further active settlements: the nearest ones by chord distance, ties by id.
            if spec.active_settlements > 1 {
                let xyz = |lat: f64, lon: f64| {
                    let (la, lo) = (lat.to_radians(), lon.to_radians());
                    (
                        we_core::math::cos(la) * we_core::math::cos(lo),
                        we_core::math::cos(la) * we_core::math::sin(lo),
                        we_core::math::sin(la),
                    )
                };
                let h = xyz(hlat, hlon);
                let mut near: Vec<(f64, SiteId)> = map
                    .settlements
                    .iter()
                    .filter(|s| s.settlement_id != home.city_id && s.population > 0)
                    .map(|s| {
                        let p = xyz(s.lat, s.lon);
                        let (dx, dy, dz) = (p.0 - h.0, p.1 - h.1, p.2 - h.2);
                        (dx * dx + dy * dy + dz * dz, s.settlement_id)
                    })
                    .collect();
                near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                for (_, id) in near.into_iter().take(spec.active_settlements as usize - 1) {
                    if let Some(mut s) = site_of(id, Lod::Active) {
                        if let Some(existing) = st.sites.get_mut(id) {
                            existing.lod = Lod::Active;
                        } else {
                            s.lod = Lod::Active;
                            st.add_site(s);
                        }
                    }
                }
            }
            let mut init = PersonInit::new("genesis.head", home.city_id);
            init.relation = Some(Relation::Head);
            init.age = spec.age_years;
            init.sex = d.head_sex;
            init.species = d.species;
            init.name = spec.name.clone();
            init.occupation = Some(home.occupation.as_str().to_string());
            let head = add(&mut st, or, init, &mut events)?;
            // The colleague and the boss work where the head does (DECISIONS 52), whatever their own trade:
            // the place graph has one workplace per occupation, so they get the head's here.
            let head_work = crate::places::place_id(seed, home.city_id, &crate::places::work_key(home.occupation.as_str()));
            for k in &home.people {
                let rel = k.relation.as_str();
                if matches!(rel, "head" | "self" | "me") {
                    continue;
                }
                let site = if st.sites.contains(k.settlement_id) {
                    k.settlement_id
                } else {
                    home.city_id
                };
                let mut init = PersonInit::new(format!("genesis.kin.{}", k.person_id.0), site);
                init.relation = Some(relation_of(rel));
                init.head = Some(head);
                init.name = Some(k.name.clone());
                if k.sex.is_some() {
                    init.sex = k.sex;
                }
                init.occupation = k.occupation.as_ref().map(|o| o.as_str().to_string());
                init.species = d.species;
                let pid = add(&mut st, or, init, &mut events)?;
                if works_with_head(rel) && site == home.city_id {
                    if let Some(job) = st.people.get_mut(pid).and_then(|p| p.econ.job.as_mut()) {
                        job.place = Some(head_work);
                    }
                }
            }
            (home.city_id, head)
        }
        _ => {
            let mut site = SiteState::new(BARE_SITE, or.bare.lat, or.bare.lon, now, or.bare.day_min);
            site.lod = Lod::Active;
            site.population = cfg.bare_population;
            site.tech = spec.tech;
            st.add_site(site);
            let mut init = PersonInit::new("genesis.head", BARE_SITE);
            init.relation = Some(Relation::Head);
            init.age = spec.age_years;
            init.sex = d.head_sex;
            init.species = d.species;
            init.name = spec.name.clone();
            let head = add(&mut st, or, init, &mut events)?;
            (BARE_SITE, head)
        }
    };
    // Further residents of the home settlement: the roster households near the genesis household
    // are materialised from natural keys (w1 3.16) as whole households; the rest of the roster
    // stays statistical until an observed agent comes near (owner decision 10, w1 8.5).
    let roster = roster(seed, spec, cfg, d, first_epoch(d, &st))?;
    for i in roster.near(&BTreeSet::from([0])) {
        materialise_household(&mut st, or, &roster, i, now, &mut events)?;
    }
    let ids: BTreeSet<PersonId> = st.people.keys().collect();
    name_people(&mut st, or, &ids, &mut events);
    events.extend(we_sim::homes::assign(&mut st));
    origins_and_gear(&mut st, &ids, radius_km(d, or));
    let sites: Vec<SiteId> = st.sites.keys().collect();
    for s in sites {
        we_sim::langs::refresh(&mut st, s, now);
    }
    // Starting knowledge of every genesis person (w1 3.2 step 7 [NEW]: not only the head).
    starting_knowledge(&mut st, &ids, &mut events);
    let info = GenesisInfo {
        home_site,
        head: Some(head),
        year: d.year,
        attempts: d.attempts,
        persons: st.people.len() as u32,
    };
    Ok((st, events, info))
}

pub(super) fn relation_of(key: &str) -> Relation {
    match key {
        "mother" => Relation::Mother,
        "father" => Relation::Father,
        "brother" => Relation::Brother,
        "sister" => Relation::Sister,
        "grandmother" => Relation::Grandmother,
        "grandfather" => Relation::Grandfather,
        "husband" => Relation::Husband,
        "wife" => Relation::Wife,
        "spouse" => Relation::Spouse,
        "partner" => Relation::Partner,
        "son" => Relation::Son,
        "daughter" => Relation::Daughter,
        "cousin" => Relation::Cousin,
        "neighbor" | "neighbour" => Relation::Neighbor,
        "landlord" => Relation::Landlord,
        "colleague" | "coworker" => Relation::Colleague,
        _ => Relation::Acquaintance,
    }
}

pub(super) fn add(
    st: &mut WorldState,
    or: &WorldOracles,
    init: PersonInit,
    events: &mut Vec<SimEvent>,
) -> Result<PersonId, GenesisError> {
    let (id, ev) = st
        .add_person(or, init)
        .map_err(|e| GenesisError::Sim(e.to_string()))?;
    events.extend(ev);
    Ok(id)
}

/// Site reasons of the home settlement in the map lore. The society engine records reasons for
/// every settlement of the map, so a home missing there is a broken map, not a site without tags.
pub fn home_reasons(lore: &MapLore, home: SiteId) -> Result<Vec<we_society::geo::Reason>, GenesisError> {
    lore.site_reasons
        .get(&home)
        .cloned()
        .ok_or_else(|| GenesisError::Sim(format!("home settlement {home:?} has no site reasons in the map lore")))
}

/// A head age from `u` in [0, 1): the inverse of the linear-falling density on
/// [`HEAD_AGE_MIN`, `HEAD_AGE_MAX`].
pub fn head_age(u: f64) -> f64 {
    HEAD_AGE_MAX - (HEAD_AGE_MAX - HEAD_AGE_MIN) * (1.0 - u.clamp(0.0, 1.0)).sqrt()
}
