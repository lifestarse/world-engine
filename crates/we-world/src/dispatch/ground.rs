//! \[NEW\] The ground of the places of a settlement: one store (`LandStore`) for all that grows and dies there. What the world
//! laid down (`we_sim::soil`) and the wood it took (`we_sim::woods`) go into it with their days, the wildfires burn it, and
//! the world is told what stands on it now.
use super::world_facts::open_site;
use super::*;
use we_acts::SnowPack;
use we_acts_material::family::MAX_CATCHUP_DAYS;
use we_acts_material::land::{
    self, DayWeather, HerdNews, Herders, LaCut, LaFelled, LaLaid, LandStore, Matter, Past, Plot,
    Wild,
};
use we_contracts::animals::WildStock;
use we_contracts::env::GroundHarm;
use we_contracts::lump::Sink;
use we_core::rng::{Domain, Stream};
use we_core::time::STD_DAY_MINUTES;
use we_mind::person::trades;
use we_planet::ores::lies_kg_m2;
use we_planet::records::Resource;
use we_sim::state::GroundStrike;
use we_sim::woods::{self, Woods};

/// Life had so long to cover the open country before anybody looked at it, days: after 300 years its stocks stand \[A\].
const WILD_DAYS: usize = 300 * 365;
/// A longer year than this is read as this many of its days.
const YEAR_MOST: f64 = 4000.0;
/// Loose earth, kg/m3 \[A\].
const EARTH_KG_M3: f64 = 1300.0;
/// Depth to which a ditch or a pit goes, m \[A\]: earth and depth give the ground it takes.
const DIG_M: f64 = 0.5;
/// The ground a person or a beast treads on in a day between the houses, m2 \[A\]: some 1.5 km of steps 0.3 m wide.
const TREADS_M2: f64 = 450.0;
/// Water that a drain lets out of a place, mm \[A\]: what stands in the pores that a ditch empties.
const DRAIN_MM: f64 = 50.0;

/// A year of the weather of a site, day by day.
struct Year {
    from_s: f64,
    long_s: f64,
    days: Vec<DayWeather>,
}

/// \[A\] Coal that can be dug from the surface, kg on a m2 of a country as rich in it as can be: a seam of 1 m crops out on a
/// thousandth of it.
const COAL_KG_M2: f64 = 1.3;
/// \[A\] Heat of dry peat against that of coal; the part of the clay of a country that is pure and lies bare.
const PEAT_AS_COAL: f64 = 0.58;
const CLAY_BARE: f64 = 0.01;
/// \[A\] Each herder gives the beasts so many seconds a day.
const HERDER_S: f64 = 8.0 * 3600.0;
/// \[A\] Those who were caught in the first years of a herd have mostly been replaced in the wild since: one in so many is missing still.
const CAUGHT_AGO: f64 = 10.0;
const HERDS: Domain = Domain("world.herds");

const DAY_S: f64 = 86_400.0;

impl Year {
    /// The day of that season.
    fn at(&self, day: i64) -> Option<&DayWeather> {
        let part = (day as f64 * DAY_S - self.from_s).rem_euclid(self.long_s) / self.long_s;
        let n = self.days.len();
        self.days.get(((part * n as f64) as usize).min(n - 1))
    }
}

/// The matter of the world as the ground takes it.
fn kg_of(stuff: &we_contracts::lump::Stuff) -> BTreeMap<String, f64> {
    stuff.iter().map(|(k, g)| (k.clone(), g.kg())).collect()
}

impl<S: EventStore> Engine<S> {
    /// Changes the land store; None = this world has none.
    pub(crate) fn with_land<R>(&mut self, f: impl FnOnce(&mut LandStore) -> R) -> Option<R> {
        self.at_land(|fam| fam.with_land(f), true)
    }

    /// \[NEW\] What the land store tells to who changes nothing in it; None = this world has none.
    pub(crate) fn see_land<R>(&mut self, f: impl FnOnce(&LandStore) -> R) -> Option<R> {
        self.at_land(|fam| fam.see_land(f), false)
    }

    /// The land family with the store of the world in it; `keep`: what it holds afterwards is the store of the world.
    fn at_land<R>(&mut self, f: impl FnOnce(&MaterialFamily) -> R, keep: bool) -> Option<R> {
        let acts = Arc::clone(&self.acts);
        let id = FamilyId::new(we_acts_material::common::LAND).ok()?;
        let fam = acts.registry.material_of(&id)?;
        acts.load_states(&self.st.acts);
        let out = f(fam);
        if keep {
            self.st.acts.keep_family(fam);
        }
        self.settle_adapters(&acts, "ground");
        Some(out)
    }

    /// The open ground a thing at a place falls on: under a roof it is carried out into the yard. The flag tells water,
    /// which carries it off. None = no settlement has such a place.
    fn ground_at(&self, place: PlaceId) -> Option<(SiteId, PlaceId, bool)> {
        let known = we_sim::remains::place_kind(&self.st, place)?;
        let at = if known.indoors {
            self.st.yard(known.site)
        } else {
            place
        };
        Some((known.site, at, known.wet))
    }

    /// The plants that grow by themselves around a site.
    fn plants_of(&self, site: SiteId) -> Wild {
        let wild = self.st.sites.get(site).and_then(|s| s.wild.as_ref());
        wild.map_or(*Wild::given(), |w| Wild::of(&w.flora))
    }

    /// Before the grounds live their day each of them hears what plants live around it, and how long the year is.
    pub(super) fn tell_plants(&mut self) {
        let seen = self.see_land(|x| {
            let rows = x.plots.iter().filter(|(_, p)| p.ground.wild.is_none());
            let new = rows.map(|(at, _)| at.clone()).collect::<Vec<_>>();
            (x.year_d, new)
        });
        let Some((known_d, new)) = seen else { return };
        let year_s = self.or.model.as_ref().map(|m| m.sky.year_s());
        let year_d = year_s.unwrap_or(self.or.bare.year_s) / DAY_S;
        let mut of = BTreeMap::new();
        let mut told = Vec::new();
        for at in new {
            let TargetRef::Place(p) = at else { continue };
            if let Some(site) = open_site(&self.st, p) {
                let wild = *of.entry(site).or_insert_with(|| self.plants_of(site));
                told.push((at, wild));
            }
        }
        if told.is_empty() && known_d == year_d {
            return;
        }
        self.with_land(|x| {
            x.year_d = year_d;
            for (at, wild) in told {
                if let Some(p) = x.plots.get_mut(&at) {
                    p.ground.wild = Some(Box::new(wild));
                }
            }
        });
    }

    fn area_of(&self, site: SiteId, place: PlaceId) -> f64 {
        let row = self.graphs.get(&site).and_then(|g| g.place(place));
        row.and_then(|p| p.area_m2)
            .unwrap_or(crate::places::STREET_M2)
    }

    /// The weather of a year of a site that ended on `day`; None = nobody knows it.
    fn year_of(&self, site: SiteId, day: i64) -> Option<Year> {
        let year = self.or.model.as_ref().map(|m| m.sky.year_s());
        let long_s = year.unwrap_or(self.or.bare.year_s).max(DAY_S);
        let n = (long_s / DAY_S).round().clamp(1.0, YEAR_MOST) as i64;
        let world = DayWorld {
            eng: self,
            sites: Default::default(),
            hours: Default::default(),
            misses: Default::default(),
        };
        let place = TargetRef::Place(self.st.wild_place(site));
        let mut snow = SnowPack::default();
        let days: Option<Vec<DayWeather>> = (day - n..day)
            .map(|d| {
                let w = world.day_weather(&place, d, snow)?;
                snow = w.snow;
                Some(w.into())
            })
            .collect();
        Some(Year {
            from_s: (day - n) as f64 * DAY_S,
            long_s,
            days: days?,
        })
    }

    /// The open country of these settlements, as life has made it before anybody looked: once for each. It is the share
    /// of the land of the settlement that falls to the followed people, and their workplaces in the woods are parts of it.
    pub(crate) fn lay_out_ground(&mut self, sites: &[SiteId]) {
        // No planet, no country around.
        if self.or.model.is_none() || sites.is_empty() {
            return;
        }
        let rows: Vec<(SiteId, TargetRef)> = sites
            .iter()
            .map(|s| (*s, TargetRef::Place(self.st.wild_place(*s))))
            .collect();
        let new = self.see_land(|x| {
            let new = rows.into_iter().filter(|(_, w)| !x.plots.contains_key(w));
            new.collect::<Vec<_>>()
        });
        let today = self.st.now.minute().0.div_euclid(STD_DAY_MINUTES);
        for (site, wild) in new.unwrap_or_default() {
            self.read_wild(site);
            let heads = self.st.residents(site).len().max(1) as f64;
            let Some(m2) = self.st.sites.get(site).and_then(|s| {
                let km2 = s.wild.as_ref()?.land_km2 / s.population.max(1) as f64;
                (km2 > 0.0).then_some(km2 * 1.0e6 * heads)
            }) else {
                continue;
            };
            let Some(year) = self.year_of(site, today) else {
                self.gap(
                    "world.ground.weather",
                    format!("{site:?}: no year of weather"),
                );
                continue;
            };
            let years = (WILD_DAYS / year.days.len()).max(1) as u32;
            let past = Past {
                year: &year.days,
                from: today - year.days.len() as i64,
                years,
                year_d: year.long_s / DAY_S,
                plants: self.plants_of(site),
            };
            let mut plot = Plot::wild(m2, &past);
            we_sim::wild::hunted_before(&mut self.st, site);
            let fields = self.fields_of_past(site, &mut plot, &past, today);
            let m2 = plot.area_m2;
            let kg = plot.wood_kg_m2() * m2;
            let (coal, clay) = self.dug_of(site);
            let stands = Woods {
                kg,
                full_kg: kg,
                grows_kg_day: plot.wood_grows_kg_m2(&year.days) * m2,
                stand_kg: plot.trunks_kg_m2() * m2,
                straw_kg: plot.straw_kg_m2() * m2,
                coal_kg: coal * m2,
                clay_kg: clay * m2,
                ..Woods::none(self.st.now)
            };
            woods::stands(&mut self.st, site, stands);
            self.herd_of_past(site, &wild, plot, &past, today);
            let seed = self.st.seed;
            let parts: Vec<TargetRef> = crate::places::wood_keys()
                .map(|k| TargetRef::Place(crate::places::place_id(seed, site, &k)))
                .collect();
            self.with_land(|x| {
                for part in parts {
                    x.part_of.insert(part, wild.clone());
                }
                for (at, field) in fields {
                    x.plots.entry(at).or_insert(field);
                }
            });
        }
    }

    /// What burns, as coal, and clay that can be dug around a site, kg on a m2 of its country.
    fn dug_of(&self, site: SiteId) -> (f64, f64) {
        let rich = self.or.model.as_ref().and_then(|m| {
            let s = self.st.sites.get(site)?;
            m.planet.resources_at(m.planet.nearest(s.lat, s.lon)).ok()
        });
        rich.map_or((0.0, 0.0), |r| {
            let of = |k: Resource| r[k.index()].max(0.0);
            // Peat lies open; of the coal only what crops out is found.
            let peat = lies_kg_m2(Resource::Peat, of(Resource::Peat));
            let clay = lies_kg_m2(Resource::Clay, of(Resource::Clay));
            (
                of(Resource::Coal) * COAL_KG_M2 + peat * PEAT_AS_COAL,
                clay * CLAY_BARE,
            )
        })
    }

    /// \[NEW\] The kind that the people of a site herd, as it lives wild around it now: the one whose herd
    /// gives most food for an hour of its keepers (`land::herd_pays`). Who has beasts keeps to their kind.
    pub(crate) fn herd_kind(&self, site: SiteId) -> Option<(String, WildStock)> {
        let s = self.st.sites.get(site)?;
        let wild = s.wild.as_ref()?;
        let yard = TargetRef::Place(self.st.yard(site));
        // Between two acts the store of the family may hold nothing.
        self.acts.load_states(&self.st.acts);
        let kept = self.land_store(|x| {
            let live = x.herd.values().filter(|r| !r.dead);
            let mut bodies = live.filter_map(|r| r.body.as_ref());
            let own = bodies.find(|b| *x.ground_of(&b.stands) == *x.ground_of(&yard));
            own.map(|b| (b.sp.clone(), b.card))
        });
        self.acts.release_states();
        let kept = kept.flatten();
        let mut rows = we_sim::wild::game(wild, we_sim::wild::people_near(s), false);
        if let Some((name, card)) = kept {
            // The country may have none of them left.
            let none = WildStock {
                per_km2: 0.0,
                full_km2: 0.0,
                young_a_day: 0.0,
                stray_km: 0.0,
                card,
            };
            return Some(rows.remove_entry(&name).unwrap_or((name, none)));
        }
        let (hands, need) = (
            self.herders(site),
            we_sim::wild::need_kcal_h(&self.st, site)?,
        );
        (rows.into_iter())
            .filter_map(|(name, s)| Some((land::herd_pays(&s, hands, need)?, name, s)))
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))
            .map(|(_, name, s)| (name, s))
    }

    /// How many of a site live by its beasts.
    fn herders(&self, site: SiteId) -> f64 {
        let hands = self.st.people.iter().filter(|(_, p)| {
            let job = p.econ.job.as_ref();
            p.core.alive && p.is_at(site) && job.is_some_and(|j| trades::in_herds(&j.occupation))
        });
        hands.count() as f64
    }

    /// The draws of the beasts that a site took out of the wild.
    pub(crate) fn herd_key(&self, site: SiteId) -> Stream {
        Stream::root(self.seed).domain(HERDS).sub(site)
    }

    /// The country goes into the land store, and with it the herd of the people of the site where some of them live by one:
    /// it lived there in the last years and is as large as their hands, the grass and the hay made it (`land::past_herd`).
    fn herd_of_past(
        &mut self,
        site: SiteId,
        wild: &TargetRef,
        country: Plot,
        past: &Past<'_>,
        today: i64,
    ) {
        let mut by_trade: BTreeMap<String, f64> = BTreeMap::new();
        for (_, p) in self.st.people.iter() {
            let job = p.econ.job.as_ref().map(|j| &j.occupation);
            let job = job.filter(|j| p.core.alive && p.is_at(site) && trades::in_herds(j));
            if let Some(trade) = job {
                *by_trade.entry(trade.clone()).or_default() += 1.0;
            }
        }
        let hands: f64 = by_trade.values().sum();
        let kind = self.herd_kind(site);
        let place = self.st.yard(site);
        let yard = TargetRef::Place(place);
        let mut own = LandStore::default();
        own.plots.insert(wild.clone(), country);
        if let Some((sp, of)) = kind.filter(|_| hands > 0.0) {
            let m2 = self.area_of(site, place);
            let there = self.see_land(|x| x.plots.get(&yard).cloned()).flatten();
            let mut ground = there.unwrap_or_else(|| Plot {
                area_m2: m2,
                ..Plot::default()
            });
            ground.ground.wild = Some(Box::new(past.plants));
            own.plots.insert(yard.clone(), ground);
            let herders = Herders {
                range: wild,
                yard: &yard,
                road_m: we_sim::homes::field_road_m(&self.st, site),
                sp: &sp,
                of,
                seconds: (hands * HERDER_S).min(self.herd_asks_s(site)),
                key: self.herd_key(site),
            };
            let caught = land::past_herd(&mut own, past, &herders, today);
            we_sim::wild::taken(&mut self.st, site, &sp, caught as f64 / CAUGHT_AGO);
            let live: Vec<TargetRef> = own.herd.keys().cloned().collect();
            for (trade, n) in by_trade.iter().filter(|_| !live.is_empty()) {
                we_sim::lacks::worked_before(&mut self.st, site, trade, *n);
            }
            for id in live {
                if let TargetRef::Actor(ActorId::Creature(id)) = id {
                    self.new_beast(site, place, id, &sp);
                }
            }
        }
        self.with_land(|x| x.join(own));
    }

    /// What fell on the ground of the places since the last call goes to the land store, with the wood that was taken and
    /// what the wildfires burnt; it acts there on its days.
    pub(super) fn fall_to_ground(&mut self, at: Instant, day: i64) {
        let mut rows = Vec::new();
        let mut sites = BTreeSet::new();
        for (place, days) in self.st.take_laid() {
            let Some((site, ground, wet)) = self.ground_at(place) else {
                self.gap("world.ground.no_place", format!("{place:?}"));
                continue;
            };
            sites.insert(site);
            if wet {
                for row in days.into_values() {
                    self.st.matter_out.came(Sink::Ground, &row.stuff);
                    self.st.matter_out.out(Sink::Water, &row.stuff);
                }
                continue;
            }
            let m2 = self.area_of(site, ground);
            let ground = TargetRef::Place(ground);
            rows.extend(days.into_iter().map(|(to, row)| {
                let laid = LaLaid {
                    place: ground.clone(),
                    from: row.from,
                    to,
                    kg: kg_of(&row.stuff),
                };
                (m2, laid)
            }));
        }
        let sites: Vec<SiteId> = sites.into_iter().collect();
        self.lay_out_ground(&sites);
        let mut felled = Vec::new();
        for site in self.st.sites.keys().collect::<Vec<_>>() {
            let wild = self.st.wild_place(site);
            let taken = woods::take_felled(&mut self.st, site);
            for (what, kg) in [
                (LaCut::Wood, taken.wood_kg),
                (LaCut::Trunks, taken.trunks_kg),
                (LaCut::Straw, taken.straw_kg),
            ] {
                if kg > 0.0 {
                    felled.push((TargetRef::Place(wild), what, kg));
                }
            }
            let s = self.st.sites.get_mut(site);
            let share = s.map_or(0.0, |s| s.hazards.take_burnt());
            if share > 0.0 {
                self.st.ground_struck.push(GroundStrike {
                    place: wild,
                    at,
                    harm: GroundHarm::Burnt,
                    share,
                });
            }
        }
        self.dig_for_houses();
        if rows.is_empty() && felled.is_empty() {
            return;
        }
        self.with_land(|x| {
            for (m2, row) in rows {
                let place = x.ground_of(&row.place).clone();
                x.plots.entry(place).or_insert_with(|| Plot {
                    area_m2: m2,
                    ..Plot::default()
                });
                x.lay(row);
            }
            let from = x.last_day.map_or(day, |d| (d + 1).min(day));
            for (place, what, kg) in felled {
                x.felled.push(LaFelled {
                    what,
                    place,
                    from,
                    to: day,
                    kg,
                });
            }
        });
    }

    /// The earth and the stone of the houses come out of the ground around the settlement: the earth of the open country,
    /// the stones that lie in the yard and the rock below.
    fn dig_for_houses(&mut self) {
        let mut short = Vec::new();
        for (site, dug) in self.st.take_dug() {
            let wild = TargetRef::Place(self.st.wild_place(site));
            let yard = TargetRef::Place(self.st.yard(site));
            let got = self.with_land(|x| {
                let yard = x.ground_of(&yard).clone();
                x.quarry(&yard, dug.rock_kg);
                x.dig_out(&wild, dug.earth_kg)
            });
            let lack = dug.earth_kg - got.unwrap_or(0.0);
            if lack > 1e-6 * dug.earth_kg.max(1.0) {
                short.push(format!("{site:?}: {lack:.0} kg of earth from nowhere"));
            }
        }
        for about in short {
            self.gap("world.ground.no_earth", about);
        }
    }

    /// Before the herds live their day: each beast stands where the world has it, who follows a man is with him, and all
    /// who walk there tread the yards.
    pub(super) fn tend_herds(&mut self) {
        let now = self.st.now;
        let beasts = self.see_land(|x| {
            let kept = x.herd.iter().filter(|(_, r)| r.body.is_some() && !r.dead);
            kept.map(|(id, r)| (id.clone(), r.follow.clone()))
                .collect::<Vec<_>>()
        });
        let mut stand: Vec<(TargetRef, PlaceId, SiteId, f64)> = Vec::new();
        let mut feet: BTreeMap<PlaceId, f64> = BTreeMap::new();
        for (id, follow) in beasts.unwrap_or_default() {
            let TargetRef::Actor(me) = id else { continue };
            if let Some(TargetRef::Actor(leader)) = follow {
                if let Some(p) = we_sim::agents::actor_at(&self.st, leader, now) {
                    crate::engine::place_now(&mut self.st, me, p);
                }
            }
            let at = self.st.whereabouts.place_at(me, now);
            let Some((site, ground, false)) = at.and_then(|p| self.ground_at(p)) else {
                continue;
            };
            *feet.entry(ground).or_default() += 1.0;
            stand.push((id, ground, site, self.area_of(site, ground)));
        }
        for site in self.st.sites.keys().collect::<Vec<_>>() {
            // Who lives among them can catch what they have (`we_sim::illness`).
            let heads = stand.iter().filter(|(_, _, at, _)| *at == site).count();
            if let Some(s) = self.st.sites.get_mut(site) {
                s.sick.beasts = heads as f64;
            }
            let yard = self.st.yard(site);
            *feet.entry(yard).or_default() += self.st.residents(site).len() as f64;
        }
        let ranges: Vec<TargetRef> = (stand.iter())
            .map(|(_, _, site, _)| TargetRef::Place(self.st.wild_place(*site)))
            .collect();
        self.with_land(|x| {
            for ((id, ground, _, m2), range) in stand.into_iter().zip(ranges) {
                let at = x.ground_of(&TargetRef::Place(ground)).clone();
                x.plots.entry(at.clone()).or_insert_with(|| Plot {
                    area_m2: m2,
                    ..Plot::default()
                });
                let range = Some(range).filter(|r| *r != at && x.plots.contains_key(r));
                if let Some(b) = x.herd.get_mut(&id).and_then(|r| r.body.as_mut()) {
                    (b.stands, b.range) = (at, range);
                }
            }
            for (place, heads) in feet {
                if let Some(p) = x.plots.get_mut(&TargetRef::Place(place)) {
                    p.trodden = heads * TREADS_M2 / p.area_m2.max(1.0);
                }
            }
        });
    }

    /// \[NEW\] What was taken out of the open country is missing there, and it lives on to now; the germs of the beasts take their part
    /// of the herds (`we_sim::wild::live`).
    pub(crate) fn wild_lives(&mut self, at: Instant) {
        let caught = self.with_land(|x| x.take_taken()).unwrap_or_default();
        for ((place, sp), n) in caught {
            let TargetRef::Place(p) = place else { continue };
            if let Some((site, _, _)) = self.ground_at(p) {
                we_sim::wild::taken(&mut self.st, site, &sp, n);
            }
        }
        for (site, n) in we_sim::wild::live(&mut self.st, &self.or, at) {
            let yard = TargetRef::Place(self.st.yard(site));
            self.with_land(|x| x.fall_ill(&yard, n as usize));
        }
    }

    /// After their day the world hears who was born in the herds and who died.
    pub(super) fn herd_news(&mut self, at: Instant) {
        let news = self.with_land(|x| std::mem::take(&mut x.herd_news));
        for row in news.unwrap_or_default() {
            match row {
                HerdNews::Born { id, sp, place } => {
                    let (TargetRef::Actor(ActorId::Creature(id)), TargetRef::Place(place)) =
                        (id, place)
                    else {
                        continue;
                    };
                    if let Some((site, _, _)) = self.ground_at(place) {
                        self.new_beast(site, place, id, &sp);
                    }
                }
                HerdNews::Died {
                    id,
                    sp: _,
                    kg,
                    fat_kg,
                    owner,
                    day: _,
                    cause,
                } => {
                    if let TargetRef::Actor(ActorId::Creature(id)) = id {
                        self.herd_died(id, kg, fat_kg, owner, cause, at);
                    }
                }
            }
        }
    }

    /// The days of a long gap that the day upkeep will not go through one by one: each ground lives them by the weather
    /// of a year of its site.
    pub(super) fn far_ground(&mut self, day: i64) {
        let to = day - MAX_CATCHUP_DAYS;
        let late = self.see_land(|x| {
            let late = x.last_day.is_some_and(|d| d < to);
            let places = x.plots.keys().filter(|_| late).cloned();
            places.collect::<Vec<TargetRef>>()
        });
        let mut site_of = BTreeMap::new();
        for place in late.unwrap_or_default() {
            let TargetRef::Place(p) = place else { continue };
            if let Some(site) = open_site(&self.st, p) {
                site_of.insert(place, site);
            }
        }
        if site_of.is_empty() {
            return;
        }
        let sites: BTreeSet<SiteId> = site_of.values().copied().collect();
        let years: BTreeMap<SiteId, Year> = sites
            .into_iter()
            .filter_map(|s| Some((s, self.year_of(s, day)?)))
            .collect();
        let grows = self.with_land(|x| {
            land::far_days(x, to, &|p, d| years.get(site_of.get(p)?)?.at(d));
            let grows = |(p, s): (&TargetRef, &SiteId)| {
                let plot = x.plots.get(p)?;
                let kg = plot.wood_grows_kg_m2(&years.get(s)?.days) * plot.area_m2;
                Some((p.clone(), *s, kg))
            };
            site_of.iter().filter_map(grows).collect::<Vec<_>>()
        });
        for (place, site, kg) in grows.unwrap_or_default() {
            if place == TargetRef::Place(self.st.wild_place(site)) {
                if let Some(w) = self.st.sites.get_mut(site).and_then(|s| s.woods.as_mut()) {
                    w.grows_kg_day = kg;
                }
            }
        }
    }

    /// The world hears what stands on the open country now: the wood people can take, and what a wildfire finds.
    pub(super) fn tell_ground(&mut self, at: Instant) {
        let known: Vec<(SiteId, TargetRef)> = self
            .st
            .sites
            .iter()
            .filter(|(_, s)| s.woods.is_some())
            .map(|(id, _)| (id, TargetRef::Place(self.st.wild_place(id))))
            .collect();
        if known.is_empty() {
            return;
        }
        let rows = self.see_land(|x| {
            let row = |(site, wild)| {
                let p = x.plots.get(&wild)?;
                let now = Woods {
                    kg: p.wood_kg_m2() * p.area_m2,
                    stand_kg: p.trunks_kg_m2() * p.area_m2,
                    straw_kg: p.straw_kg_m2() * p.area_m2,
                    ..Woods::none(at)
                };
                Some((site, now, p.fuel_kg_m2()))
            };
            known.into_iter().filter_map(row).collect::<Vec<_>>()
        });
        for (site, stands, fuel) in rows.unwrap_or_default() {
            let Some(s) = self.st.sites.get_mut(site) else {
                continue;
            };
            s.hazards.tell_fuel(fuel);
            if let Some(was) = s.woods {
                let now = Woods {
                    full_kg: was.full_kg.max(stands.kg),
                    grows_kg_day: was.grows_kg_day,
                    ..stands
                };
                woods::stands(&mut self.st, site, now);
            }
        }
    }

    /// The trees of a place, those felled there included (they keep their numbers), and whether grass is green on it. A
    /// place whose ground nobody has looked at has none.
    pub(super) fn growth_at(&self, place: PlaceId, m2: Option<f64>, tree_m: f64) -> (u32, bool) {
        let land = FamilyId::new(we_acts_material::common::LAND).ok();
        let fam = land.and_then(|id| self.acts.registry.material_of(&id));
        let row = fam.and_then(|fam| {
            fam.with_land(|x| {
                let at = TargetRef::Place(place);
                let felled = x.trees.get(&at).map_or(0, |t| t.felled);
                let p = x.plots.get(x.ground_of(&at))?;
                let stand = p.trees_on(m2.unwrap_or(p.area_m2).min(p.area_m2), tree_m);
                let trees = stand.saturating_add(if stand > 0 { felled } else { 0 });
                Some((trees, p.ground.grass.leaf.c > 0.0))
            })
        });
        row.unwrap_or_default()
    }

    /// Earthworks move real earth, m3. Out of a ditch or a pit it is thrown up beside it: the ground is turned and what grew
    /// there rots in it. A dam takes the earth out of the ground of the yard and heaps it where it stands. A drain lets the
    /// water out.
    pub(super) fn earth_moved(&mut self, place: PlaceId, kind: &str, m3: f64) {
        let Some((site, at, wet)) = self.ground_at(place) else {
            self.gap("world.ground.no_place", format!("{place:?}"));
            return;
        };
        let (yard, m2) = (self.st.yard(site), self.area_of(site, at));
        let yard_m2 = self.area_of(site, yard);
        self.with_land(|x| {
            let mut plot = |p: PlaceId, m2: f64| {
                let p = TargetRef::Place(p);
                let p = x.ground_of(&p).clone();
                let new = || Plot {
                    area_m2: m2,
                    ..Plot::default()
                };
                x.plots.entry(p.clone()).or_insert_with(new);
                p
            };
            match kind {
                "dam" => {
                    let from = plot(if wet || at != yard { yard } else { at }, yard_m2);
                    let to = plot(at, m2);
                    if from == to {
                        return;
                    }
                    let (mut kg, mut m) = (0.0, Matter::NONE);
                    if let Some(p) = x.plots.get_mut(&from) {
                        let (dug, with) = p.ground.dig(m3 * EARTH_KG_M3 / p.area_m2.max(1.0));
                        (kg, m) = (dug * p.area_m2, with.times(p.area_m2));
                    }
                    if let Some(p) = x.plots.get_mut(&to) {
                        let a = p.area_m2.max(1.0);
                        p.ground.heap(kg / a, m.times(1.0 / a));
                    }
                }
                "drained" => {
                    let p = plot(at, m2);
                    if let Some(p) = x.plots.get_mut(&p) {
                        p.ground.drain(DRAIN_MM);
                    }
                }
                _ => {
                    let p = plot(at, m2);
                    if let Some(p) = x.plots.get_mut(&p) {
                        p.ground.pull((m3 / DIG_M / p.area_m2.max(1.0)).min(1.0));
                    }
                }
            }
        });
    }
}
