//! Local hazards of a settlement (w1 3.28, s10 2.1-2.6, 6.1) run by the daily pipeline: the
//! we-hazards day stepper over the site's facts from the planet and hourly weather from the
//! [`WeatherOracle`](crate::oracles::WeatherOracle), and every resulting `WorldEffect` applied
//! through the world's single writers (wounds via `apply_effects`, deaths via `life`, displacement
//! and rumour via `wide`). Household fires stay with `wide` (one roll per address), so the stepper
//! is given no hearths. Places come from the place graph of the site (`WorldOracles::place_graph`),
//! people stand where the whereabouts registry had them at the minute of an event, and at home on days
//! nobody steps them (`stand_of`, DECISIONS 63, 65). Missing planet, weather or place data is a gap, never a substituted site or
//! sky.
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::life::apply_deaths;
use crate::oracles::{WeatherOracle, WorldOracles};
use crate::state::{Person, WorldState};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::saves::SaveEffect;
use we_checks::{DiceScope, DiceSource, RollKey};
use we_contracts::effect::Effect;
use we_contracts::scales::FearState;
use we_contracts::space::{Address, Place, PlaceGraph};
use we_core::id::{derive_id, ActorId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::rng::{Domain, Stream};
use we_core::sched::Lod;
use we_core::time::{DayClock, Epoch, Instant, LocalDay, Span, JULIAN_YEAR_SECONDS, MINUTES_PER_YEAR};
use we_contracts::genesis::TechTier;
use we_environ::dwelling::{roof_material, wall_material, DwellingClimate, HousingClass};
use we_hazards::cataclysm::{field_at, years_of, ActiveNode, CataclysmWorld, Detail, EventId, Exposure, HazardChannel, NodeKind, QueryError, QuerySite, Shelter};
use we_hazards::local::{self as hz, BuildingClass, HazardHour, MonthClimate, PersonInfo, PlaceInfo, WorldDay, WorldEffect};
use we_hazards::physics::volcano::RoofClass;
use we_space::whereabouts::Spot;

/// Settled people per km2: the plot area per resident that sizes the disc of the stepper
/// (`sim_footprint_km`) \[NEW\] \[unverified\].
pub const SETTLED_PER_KM2: f64 = 3000.0;
/// Importance of an eyewitness hazard rumour (w1 3.28) \[unverified\].
pub const RUMOUR_IMPORTANCE: f64 = 0.7;

/// No hearths for the house-fire roll of `we_hazards::local::daily`: household fires are rolled
/// per address in `wide` (an empty list switches the hazards roll off by its contract).
const NO_HEARTHS: &[we_hazards::local::Hearth] = &[];

/// Radius of the simulated part of a settlement, km \[NEW\] (integration v2, life:WB-05): the disc
/// whose area is the plots of the `residents` materialised persons at `SETTLED_PER_KM2` (at least
/// one plot). Every hazard outcome of the stepper lands on a place of their graph, so the lightning
/// catch area and the reach of a fire front are those of the simulated places, not of the whole
/// statistical population (which concentrated a town's strike rate on a handful of houses).
pub fn sim_footprint_km(residents: usize) -> f64 {
    ((residents.max(1) as f64 / SETTLED_PER_KM2) / core::f64::consts::PI).sqrt()
}

/// \[NEW\] (s10 9.8, spec-body-env:SPEC5-05) Structural and roof class of a building of a site: the
/// s09 3.2 wall and roof materials (`we_environ::dwelling`) of a flat block or a house at the site's
/// tech level and climate. The cold season of the site (`Site.t_cold_c`, the colder solstice, w1
/// 3.18.2) decides turf walls and roofs (below -10 C).
pub fn building_class(tech: TechTier, hsite: &hz::Site, flat: bool) -> (BuildingClass, RoofClass) {
    let climate = DwellingClimate { t_mean_c: Some(hsite.t_mean_c), t_cold_c: Some(hsite.t_cold_c), precip_mm: Some(hsite.precip_mm), biome: Some(hsite.biome), slope_deg: Some(hsite.slope_deg) }.nums();
    let class = if flat { HousingClass::Flat } else { HousingClass::House };
    (BuildingClass::of_wall(wall_material(class, tech, &climate)), hz::roof_class_of(roof_material(class, tech, &climate)))
}

/// RNG domain of derived place ids, listed in this crate's `det::DOMAINS`; the place graph of we-world
/// (`places`) derives its ids from it too. The prefix is historical: the place graph owned the domain
/// first, and the string is part of the save format (every stored place id comes from it).
pub const DOMAIN_PLACES: Domain = Domain("world.places");

/// \[NEW\] Stable id of the place `key` of a site: the one derivation of place ids, for the place graph
/// of we-world and for the hazard pass.
pub fn place_id(seed: WorldSeed, site: SiteId, key: &str) -> PlaceId {
    derive_id(Stream::root(seed).domain(DOMAIN_PLACES), (u64::from(site.cell.0), u64::from(site.nth), key))
}

/// \[NEW\] The id the place graph gives the dwelling with the key `dwelling` (`dwelling_key`) of a site.
pub fn home_place_id(seed: WorldSeed, site: SiteId, dwelling: &str) -> PlaceId {
    place_id(seed, site, &format!("home.{dwelling}"))
}

/// \[NEW\] The address key under which the place graph houses a person: their address (`Display` form),
/// or a key of their own while they have none. The one source of this rule for the hazard pass
/// (`home_on`) and for the place graph of we-world (`places::site_graph`).
pub fn dwelling_key(p: &Person) -> String {
    p.ext.address.as_ref().map_or_else(|| format!("p{}", p.core.natural), |a| a.to_string())
}

/// \[NEW\] The address of the home place `home` a person loses. That is their present address only while
/// `ext.home` still is the place of it: `homes::assign` can move people who lost nothing (the household
/// of a head who died), and `ext.home` names the old dwelling until the place graph is rebuilt. The graph
/// in use has the address of that dwelling. A place the graph has no address for (a world without
/// graphs, the own key of a person who had no address) counts as the present address.
fn address_of_home(or: &WorldOracles, seed: WorldSeed, p: &Person, home: Option<PlaceId>) -> Option<Address> {
    let moved_from = home
        .filter(|h| *h != home_place_id(seed, p.core.site, &dwelling_key(p)))
        .and_then(|h| or.roads.as_ref()?.address_of(p.core.site, h));
    moved_from.or(p.ext.address)
}

/// \[NEW\] The home place of a person on the local day `day`, the one the hazards of that day meet.
/// `ext.home` names a lost home (`Displaced.home`) until we-world rebuilds the place graph at the next
/// standard midnight; on a planet with a shorter day two local midnights can come before it. Whoever
/// lost it before `day` lives at their present address by then, in the place the rebuilt graph will
/// have for it. A home lost at the midnight that ends `day` (the household fires come before the
/// local hazards) was still theirs on that day. None = the person has no home
/// place: they never had one, or came from another site (`Handler::Travel`) since the graph was last
/// rebuilt.
pub(crate) fn home_on(seed: WorldSeed, p: &Person, day: LocalDay) -> Option<PlaceId> {
    let home = p.ext.home?;
    if !p.ext.displaced.as_ref().is_some_and(|d| d.home == Some(home) && d.day < day) {
        return Some(home);
    }
    Some(home_place_id(seed, p.core.site, &dwelling_key(p)))
}

/// \[NEW\] Gives a person the home `home` that a rebuilt place graph has for him (we-world `refresh_places`).
/// That is a new entry in the register and not a movement (DECISIONS 65): when the graph no longer has the home
/// he was registered in, his row and his trail name the new one in its place, also for the hours before the
/// rebuild, which are judged later and by the new graph. It does not matter why he has another home: he lost the
/// old one, or `homes::assign` moved him. `registered` is his home in the graph used until now; it differs from
/// `ext.home` when he lost two homes since that graph was built. `known`: whether the new graph has a place.
pub fn register_home(st: &mut WorldState, pid: PersonId, registered: Option<PlaceId>, home: Option<PlaceId>, known: impl Fn(PlaceId) -> bool) {
    let Some(p) = st.people.get_mut(pid) else { return };
    let named = core::mem::replace(&mut p.ext.home, home);
    let Some(home) = home else { return };
    for old in [registered, named].into_iter().flatten().filter(|h| !known(*h)) {
        st.whereabouts.rehome(ActorId::Person(pid), old, home);
    }
}

/// The homes of a site's living residents on a local day (`home_on`) and whether each is a flat block
/// (w1 3.18.1): the first resident with an address decides, a flat number in it means a flat; a home
/// whose residents have no address has the site's housing (`urban`: flats).
fn flat_homes(st: &WorldState, site: SiteId, day: LocalDay) -> BTreeMap<PlaceId, bool> {
    let mut seen: BTreeMap<PlaceId, Option<bool>> = BTreeMap::new();
    for (_, p) in st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site) {
        let Some(home) = home_on(st.seed, p, day) else { continue };
        let flat = seen.entry(home).or_insert(None);
        *flat = flat.or(p.ext.address.as_ref().map(|a| a.flat.is_some()));
    }
    let urban = is_urban(st, site);
    seen.into_iter().map(|(home, flat)| (home, flat.unwrap_or(urban))).collect()
}

fn is_urban(st: &WorldState, site: SiteId) -> bool {
    st.sites.get(site).is_some_and(|s| s.urban)
}

/// The places of a settlement a hazard can hit, with their buildings: every place of its graph, indoor and
/// outdoor, and the homes of its people (`site_places`). A scene takes a copy when it starts (we-links), so
/// both draw the hits of an event over the same places: these are the places of the site's present local
/// day, which the daily pass settles when it ends. `graph`: the place graph of the site
/// (`WorldOracles::place_graph`); None = nobody gave one, only the homes are known.
pub fn home_places(st: &WorldState, graph: Option<&PlaceGraph>, site: SiteId, tech: TechTier, hsite: &hz::Site) -> Vec<PlaceInfo> {
    let Some(s) = st.sites.get(site) else { return Vec::new() };
    let day = s.clock(st.epoch).local(st.now).day;
    with_buildings(st, site, day, tech, hsite, &site_places(st, graph, site, day))
}

/// The places of a site with the building of each. A place of a home has the building of that home
/// (`flat_homes`), any other place the housing of the site.
fn with_buildings(st: &WorldState, site: SiteId, day: LocalDay, tech: TechTier, hsite: &hz::Site, places: &[SitePlace]) -> Vec<PlaceInfo> {
    let flats = flat_homes(st, site, day);
    let urban = is_urban(st, site);
    places
        .iter()
        .map(|p| {
            let flat = p.home.and_then(|h| flats.get(&h).copied()).unwrap_or(urban);
            let (class, roof) = building_class(tech, hsite, flat);
            PlaceInfo { id: p.id, indoor: p.indoor, home: p.home, ground_burns: p.ground_burns, class, roof }
        })
        .collect()
}

/// Hazard dice of one site \[NEW\] (integration v2, life:WB-04): the world's hazard scope under
/// the site key, so two sites never draw the same uniforms for the same (day, tag, hour) key.
pub fn site_dice(seed: we_core::id::WorldSeed, site: SiteId) -> DiceSource {
    DiceSource::from_root(we_core::rng::Stream::root(seed).sub(site), DiceScope::Hazard)
}

/// Hourly rows and month climate of the local days of a site read through the oracle.
struct OracleDays<'a> {
    wx: &'a dyn WeatherOracle,
    lat: f64,
    lon: f64,
    clock: DayClock,
    hours: u32,
    /// Catch-up days the oracle could not give, each with its gap code (reported after the step).
    missing: core::cell::RefCell<Vec<(&'static str, WorldDay)>>,
}

impl OracleDays<'_> {
    fn month_of(&self, day: WorldDay) -> Option<MonthClimate> {
        self.wx.month_climate(self.lat, self.lon, self.clock.day_start(LocalDay(day)))
    }
    /// The hourly rows of a day the stepper can run, or the gap code of what the oracle lacks: a day
    /// without its month climate is as unknown as one without rows, no other day's month stands in.
    fn read(&self, day: WorldDay) -> Result<Vec<HazardHour>, &'static str> {
        let rows = self.wx.hazard_hours(self.lat, self.lon, self.clock.day_start(LocalDay(day)), self.hours).filter(|rows| !rows.is_empty()).ok_or("sim.hazards.no_hourly_weather")?;
        self.month_of(day).map(|_| rows).ok_or("sim.hazards.no_month_climate")
    }
}

impl hz::WeatherSource for OracleDays<'_> {
    fn hours(&self, day: WorldDay) -> Vec<HazardHour> {
        self.read(day).unwrap_or_else(|code| {
            self.missing.borrow_mut().push((code, day));
            Vec::new()
        })
    }
    /// A day without a month has no `hours` either, and `step_day` reads nothing of such a day: the
    /// default is never used.
    fn month(&self, day: WorldDay) -> MonthClimate {
        self.month_of(day).unwrap_or_default()
    }
}

/// Gap: nobody gave the place graph of the site, so only the homes of its people are known places.
pub const NO_GRAPH_GAP: &str = "sim.hazards.no_place_graph";
/// Gap: living residents of the site have no whereabouts row, or stand in a place that is not a place
/// of the site, or have no home on a day nobody steps them (`stand_of`). The pass puts them in no place
/// (no roof is assumed).
pub const NO_PLACE_GAP: &str = "sim.hazards.no_place";

/// The home a place belongs to: the nearest of the place itself and its parents that is a home of
/// somebody (a room or a yard belongs to the entry of its dwelling, DECISIONS 61).
fn home_of<'a>(place: &'a Place, by_id: &BTreeMap<PlaceId, &'a Place>, homes: &BTreeSet<PlaceId>) -> Option<PlaceId> {
    let mut cur = place;
    // A checked graph has no cycle of parents; the bound ends the walk in one that was not checked.
    for _ in 0..by_id.len() {
        if homes.contains(&cur.id) {
            return Some(cur.id);
        }
        cur = by_id.get(&cur.parent?)?;
    }
    None
}

/// \[NEW\] A place of a site as the hazard passes find it, before its building is looked up
/// (`with_buildings`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SitePlace {
    pub id: PlaceId,
    pub indoor: bool,
    /// The home the place belongs to, if any (`home_of`).
    pub home: Option<PlaceId>,
    pub ground_burns: bool,
}

/// \[NEW\] The places of a site in id order: every place of its graph, indoor and outdoor, and the homes
/// the graph does not have (a home is a roof). A place for which `gone` holds, or that belongs to a home of
/// `left`, is no place any more: a ruin its people left before the day (`site_places`).
pub(crate) fn places_of(graph: Option<&PlaceGraph>, homes: &BTreeSet<PlaceId>, left: &BTreeSet<PlaceId>, gone: impl Fn(&Place) -> bool) -> Vec<SitePlace> {
    let mut out: BTreeMap<PlaceId, SitePlace> = homes.iter().map(|h| (*h, SitePlace { id: *h, indoor: true, home: Some(*h), ground_burns: false })).collect();
    if let Some(g) = graph {
        let by_id: BTreeMap<PlaceId, &Place> = g.places.iter().map(|p| (p.id, p)).collect();
        for p in &g.places {
            let home = home_of(p, &by_id, homes);
            if home.is_none() && (gone(p) || home_of(p, &by_id, left).is_some()) {
                continue;
            }
            out.insert(p.id, SitePlace { id: p.id, indoor: p.is_indoors(), home, ground_burns: hz::ground_burns(p.kind) });
        }
    }
    out.into_values().collect()
}

/// The places of a site on the local day `day` (`places_of`): its graph and the homes its living residents
/// have on that day (`home_on`). The graph can still have dwellings that were lost since it was built;
/// one lost before `day` (its people left it, or `wide.damage` has it as a ruin) is not among the places.
pub(crate) fn site_places(st: &WorldState, graph: Option<&PlaceGraph>, site: SiteId, day: LocalDay) -> Vec<SitePlace> {
    let mut homes: BTreeSet<PlaceId> = BTreeSet::new();
    let mut left: BTreeSet<PlaceId> = BTreeSet::new();
    for (_, p) in st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site) {
        let home = home_on(st.seed, p, day);
        homes.extend(home);
        left.extend(p.ext.home.filter(|h| Some(*h) != home));
    }
    let damage = st.sites.get(site).map(|s| &s.wide.damage);
    let ruin = |a: &Address| damage.and_then(|d| d.get(&a.to_string())).is_some_and(|d| d.level >= hz::DISPLACE_LEVEL && d.day < day);
    places_of(graph, &homes, &left, |p| p.address.as_ref().is_some_and(ruin))
}

/// Where a person stands when a hazard meets him.
pub(crate) enum Stand {
    /// In a place of the site.
    In(SitePlace),
    /// In no place, under the open sky: on the road, or in a ruin.
    Road,
    /// Not at the site: at another one, or on the road between two.
    Away,
    /// No known place, or one the site does not have (`NO_PLACE_GAP`).
    Unknown,
}

/// Whether the people of a site were stepped through the local day that ends at `at`: they are now (Active or
/// Scene), and the day ends after `st.now`, the start of the slice being advanced. A day that ends at or
/// before it is caught up: the clock passed it before, so nobody was stepped through it, whatever the tier is
/// now. The daily pipeline knows its days better (a folded day ends after the clock too, but nobody acts in
/// it) and says so itself (`local_day_as`).
pub(crate) fn was_lived(st: &WorldState, site: SiteId, at: Instant) -> bool {
    at > st.now && st.sites.get(site).is_some_and(|s| matches!(s.lod, Lod::Active | Lod::Scene))
}

/// Where a person of the site stands on the day `day`, among its `places` of that day (`site_places`).
/// `when` is the instant asked for on a day the people of the site were stepped through (`was_lived`): the
/// trail of the whereabouts registry tells where he was then (`spot_at`). None = any other day: nobody moved
/// its people and the registry tells of another time, so they are at home (`home_on`), but who is held by a
/// scene is where it has him. Until the place graph is rebuilt the registry can still have a person in a home he
/// lost before the day: he lives in the next one by then. The rebuild puts that one into his trail
/// (`register_home`).
pub(crate) fn stand_of(st: &WorldState, graph: Option<&PlaceGraph>, places: &[SitePlace], pid: PersonId, day: LocalDay, when: Option<Instant>) -> Stand {
    let Some(p) = st.people.get(pid) else { return Stand::Unknown };
    let home = home_on(st.seed, p, day);
    let here = match when {
        Some(t) => match st.whereabouts.spot_at(ActorId::Person(pid), t) {
            Some(Spot::At(place)) => Some(place),
            Some(Spot::OnTheWay) => return Stand::Road,
            Some(Spot::Away) => return Stand::Away,
            None => None,
        },
        None if p.scene_held.is_some() => match st.whereabouts.where_is(ActorId::Person(pid)) {
            Some(w) if w.transit.is_some() => return Stand::Road,
            w => w.map(|w| w.place),
        },
        None => home,
    };
    let Some(here) = here else { return Stand::Unknown };
    let find = |id: PlaceId| places.binary_search_by_key(&id, |p| p.id).ok().map(|i| places[i]);
    let mut spot = find(here);
    if let Some(lost) = p.ext.home.filter(|h| Some(*h) != home) {
        spot = spot.filter(|_| !is_part_of(graph, here, lost)).or_else(|| home.and_then(find));
    }
    match spot {
        Some(x) => Stand::In(x),
        None if graph.is_some_and(|g| g.place(here).is_ok()) => Stand::Road,
        None => Stand::Unknown,
    }
}

/// Whether `place` is the home place `home` or belongs to it in the graph (`home_of`).
fn is_part_of(graph: Option<&PlaceGraph>, place: PlaceId, home: PlaceId) -> bool {
    place == home
        || graph.is_some_and(|g| {
            let by_id: BTreeMap<PlaceId, &Place> = g.places.iter().map(|p| (p.id, p)).collect();
            by_id.get(&place).is_some_and(|p| home_of(p, &by_id, &BTreeSet::from([home])).is_some())
        })
}

/// \[NEW\] The gaps of the people a hazard found in no known place (`Stand::Unknown`), one for each person and site
/// (DECISIONS 65): whoever is lost later is not hidden by the first one. Who is held by a scene is no gap, the
/// scene knows where he is.
pub(crate) fn no_place_gaps(st: &mut WorldState, site: SiteId, unplaced: BTreeSet<PersonId>) -> Vec<SimEvent> {
    unplaced.into_iter().filter_map(|pid| st.gap(NO_PLACE_GAP, format!("{pid:?}:{site:?}"))).collect()
}

/// Steps the local hazards of `site` over the local day `day` (the day that just ended at `at`). The pass
/// runs after the day; every event of a day people were stepped through meets each of them where he was
/// when it started (`stand_of`, DECISIONS 65).
pub fn local_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let lived = was_lived(st, site, at);
    local_day_as(st, or, site, day, at, lived)
}

/// `local_day` for a caller that knows whether the people of the site were stepped through the day (`lived`).
pub(crate) fn local_day_as(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, lived: bool) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get(site) else { return out };
    let (lat, lon, day_min, tech) = (s.lat, s.lon, s.day_min, s.tech);
    let clock = s.clock(st.epoch);
    let Some(wx) = or.weather.as_ref() else {
        out.extend(st.gap("sim.hazards.no_weather", format!("{site:?}")));
        return out;
    };
    if s.hazard_site.is_none() {
        let Some(model) = or.model.as_ref() else {
            out.extend(st.gap("sim.hazards.no_planet", format!("{site:?}")));
            return out;
        };
        match hz::site_of(&model.planet, lat, lon) {
            Ok(x) => {
                if let Some(s) = st.sites.get_mut(site) {
                    s.hazard_site = Some(x);
                }
            }
            Err(e) => {
                out.extend(st.gap("sim.hazards.site", format!("{site:?}:{e}")));
                return out;
            }
        }
    }
    let Some(hsite) = st.sites.get(site).and_then(|s| s.hazard_site.clone()) else { return out };
    let hours = day_min.div_ceil(60).max(1);
    let wd: WorldDay = day.0;
    let src = OracleDays { wx: wx.as_ref(), lat, lon, clock, hours, missing: core::cell::RefCell::new(Vec::new()) };
    if let Err(code) = src.read(wd) {
        out.extend(st.gap(code, format!("{site:?}")));
        return out;
    }
    // Residents where they stand (`stand_of`). A home counts as lost wherever its owner stands, and it is
    // the home of the settled day (`home_on`: never a ruin its people left before).
    let residents = st.residents(site);
    let graph = or.place_graph(site);
    let spots = site_places(st, graph, site, day);
    let places = with_buildings(st, site, day, tech, &hsite, &spots);
    let mut people: Vec<PersonInfo> = Vec::new();
    let mut unplaced: BTreeSet<PersonId> = BTreeSet::new();
    for pid in &residents {
        let Some(p) = st.people.get(*pid) else { continue };
        let place = match stand_of(st, graph, &spots, *pid, day, lived.then_some(at)) {
            Stand::In(spot) => Some(spot.id),
            Stand::Road | Stand::Away => None,
            Stand::Unknown => {
                // The scene that holds a person knows where he is; this pass does not harm him.
                if p.scene_held.is_none() {
                    unplaced.insert(*pid);
                }
                None
            }
        };
        let (h_m, kg) = p.body.as_ref().map(|b| (b.profile.cm / 100.0, b.profile.kg)).unwrap_or((1.7, 70.0));
        let home = home_on(st.seed, p, day);
        people.push(PersonInfo { id: *pid, place, home, height_m: h_m, mass_kg: kg, alive: p.core.alive, in_scene: p.scene_held.is_some() });
    }
    if graph.is_none() {
        out.extend(st.gap(NO_GRAPH_GAP, format!("{site:?}")));
    }
    let tables = hz::tables_for(&hsite, f64::from(day_min));
    let dice = site_dice(st.seed, site);
    let params = match hz::HazardParams::from_config(&or.cfg.hazards) {
        Ok(p) => p,
        Err(e) => {
            out.extend(st.gap("sim.hazards.config", e.to_string()));
            return out;
        }
    };
    let mut ledger = st.sites.get_mut(site).map(|s| core::mem::take(&mut s.hazards)).unwrap_or_default();
    let unplaced = core::cell::RefCell::new(unplaced);
    // Days the stepper did not see (rollups, a site that just became simulated) are caught up day
    // by day by `hz::daily` (w1 3.28: at most `catch_up_days`; beyond that it reports a gap).
    let ctx = hz::SettlementCtx { site: &hsite, tables: &tables, weather: &src, day_min: i64::from(day_min), settle_km: sim_footprint_km(residents.len()), tech, places: &places, people: &people, hearths: NO_HEARTHS, dice: &dice, params: &params };
    let fx = if lived {
        let day_start = wd * i64::from(day_min);
        hz::daily_at(&mut ledger, &ctx, wd, &|who, minute| {
            // Nobody lived the days before this one that are caught up with it.
            let when = (minute >= day_start).then(|| at.saturating_add(Span::minutes(minute - day_start - i64::from(day_min))));
            match stand_of(st, graph, &spots, who.id, day, when) {
                Stand::In(spot) => hz::PersonSpot::In(spot.id),
                Stand::Road => hz::PersonSpot::Open,
                Stand::Away => hz::PersonSpot::Away,
                Stand::Unknown => {
                    unplaced.borrow_mut().insert(who.id);
                    hz::PersonSpot::Open
                }
            }
        })
    } else {
        hz::daily(&mut ledger, &ctx, wd)
    };
    out.extend(no_place_gaps(st, site, unplaced.into_inner()));
    for (code, d) in src.missing.take() {
        out.extend(st.gap(code, format!("{site:?}:d{d}")));
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.hazards = ledger;
    }
    out.extend(apply_world_effects(st, or, site, day, at, &fx));
    out
}

/// Stored fear (0..100) of a panic \[NEW\]: the panic arousal floor (`arousal_fear_level`, 0.9 = 90),
/// for the daily pass and for scenes. None = the config has no panic level, a gap for the caller.
pub fn panic_fear(or: &WorldOracles) -> Option<f64> {
    or.body.cfg.arousal_fear_level.get(&FearState::Panic).map(|level| 100.0 * level)
}

/// Raises the stored fear (`mind.fear`, s07 8.5) of living people a hazard caught, at `at`
/// \[NEW\] (spec-mind-perc:F4). The intensity is 0..100 = 100 x probability of death (s06 3.18),
/// kept at the three decimals of s07 3.4; one no stronger than the fear the person still has
/// changes nothing and gives no event. The threat then meets the s06 3.17 fear save (composure,
/// as in a scene): a person who panics has at least the fear of the panic arousal floor
/// (`panic_fear`), so panic - the fear state that flees - is what passes the flee
/// threshold when the hazard itself was mostly survivable (a collapsed house is 10). A risk under
/// the d100 resolution (`MIN_ROLLED_RISK`) is not rolled. `source` keys the save. A save that could
/// not be made (no character sheet for a person with a body, a failed check, no panic level in the
/// config) is a gap. Who may now flee breaks off their action (`break_off`), so call this after the
/// survivors' new addresses are assigned: they decide where a person who lost their home can run.
pub(crate) fn frighten(st: &mut WorldState, or: &WorldOracles, at: Instant, source: &str, fear: impl IntoIterator<Item = (PersonId, f64)>) -> Vec<SimEvent> {
    let now = at.minute().0;
    let dice = DiceSource::new(st.seed, DiceScope::Hazard);
    let mut out = Vec::new();
    let mut raised = Vec::new();
    for (who, x) in fear {
        let mut x = we_mind::mind::morale::round3(x);
        if !st.people.get(who).is_some_and(|p| p.core.alive && x > p.mind.fear.at(now, &or.mind.morale)) {
            continue;
        }
        if x >= 100.0 * we_checks::saves::MIN_ROLLED_RISK {
            match crate::action::sheet_of(st, or, who, at) {
                Ok(Some(sheet)) => match or.judge.save_fear(&sheet, x.min(100.0), &dice, &RollKey::new(("hazard_fear", source, who, now))) {
                    Ok(r) if r.effect == SaveEffect::Panic => match panic_fear(or) {
                        Some(floor) => x = x.max(floor),
                        None => out.extend(st.gap("sim.hazards.fear_level", "panic")),
                    },
                    Ok(_) => {}
                    Err(e) => out.extend(st.gap("sim.hazards.fear", format!("{who:?}:{e}"))),
                },
                // a person without a body has no composure to roll: the threat alone counts
                Ok(None) => {}
                Err(e) => out.extend(st.gap("sim.hazards.fear", format!("{who:?}:{e}"))),
            }
        }
        let Some(p) = st.people.get_mut(who) else { continue };
        out.push(SimEvent::Mind(we_mind::effects::raise_fear(&mut p.mind, who, now, x, &or.mind)));
        raised.push(who);
    }
    break_off(st, or, at, &raised);
    out
}

/// \[NEW\] (spec-mind-perc:F4) Ends the current action of the people whose fear calls for flight and
/// who have somewhere to run, and wakes them, so the NPC loop decides again at this minute. The
/// daily pass runs at local midnight, when most people sleep until morning, and fear halves every
/// 10 minutes: without this no decision ever saw it. Only people the NPC loop drives; an action
/// that ends by now is left alone. we-world also calls it for people a scene released (at its end
/// or when they left it), after the release: `agents::actors` leaves out whoever a scene holds.
pub fn break_off(st: &mut WorldState, or: &WorldOracles, at: Instant, who: &[PersonId]) {
    if !or.mind.agency.fear_role {
        return;
    }
    // A pass over missed days settles an instant the clock has already left. Nobody has acted past the
    // clock by then: `daily::advance_timed` settles the missed days before the NPC turns of its slice.
    let t = at.max(st.now);
    let now = t.minute().0;
    let morale = &or.mind.morale;
    let run: Vec<PersonId> = who
        .iter()
        .copied()
        .filter(|pid| st.people.get(*pid).is_some_and(|p| p.plan.busy_until > now && p.mind.fear.at(now, morale) >= morale.flee_threshold))
        .filter(|pid| crate::action::flee_target(st, or, *pid, t).is_some())
        .collect();
    if run.is_empty() {
        return;
    }
    let acting: BTreeSet<PersonId> = crate::agents::actors(st, None).into_iter().collect();
    for pid in run.into_iter().filter(|pid| acting.contains(pid)) {
        let ctx = st.step_ctx(pid, t);
        let Some(p) = st.people.get_mut(pid) else { continue };
        let old = p.plan.busy_until;
        p.plan.busy_until = now;
        p.ext.woke = p.ext.woke.min(now);
        if let Some(b) = p.body.as_mut() {
            b.wake(we_body::types::Cause::Forced, &ctx, &or.body, &mut Vec::new());
        }
        st.schedule_wake(pid, Some(old));
    }
}

/// Cause of a hazard death as the event log names it, for the daily pass and for a death in a scene.
pub fn death_code(cause: hz::DeathCause) -> String {
    format!("{cause:?}").to_lowercase()
}

/// Applies the effects of the hazard stepper through the world's writers. \[NEW\]
/// (spec-mind-perc:F4, s07 8.5) A person the hazard threatened or wounded is frightened: their
/// stored fear (`mind.fear`) is raised at `at` to the strongest threat of the day, 100 x the
/// event's expected lethality at their place (as the scene's hazard fear) or the s06 threat level
/// of the wound they got, so the Flee role of the NPC loop reacts to it. The dead are not, and an
/// event of an earlier day (a catch-up) frightens nobody now: `hz::daily` gives no `Threat` for it
/// and marks its wounds not `fresh`. Who loses a home without having an address yet (they came from
/// another site, `Handler::Travel`) gets one first, so the loss is recorded and they are rehoused as
/// everybody else; a loss that cannot be recorded is a gap and no `Displaced` event. A home that is
/// on record as lost already (it burnt in `wide::house_fires` at the same midnight, or its people fled
/// from it before it fell) is not lost again: the person lives elsewhere by now, and the first record
/// stands. The loss of a next home before the place graph is rebuilt moves `ext.home` on to it, so
/// `ext.home` names the last home lost until the rebuild (`home_on`, `action::shelter_of`). The
/// address of a home that fell (`address_of_home`: not always the present one) gets a row in
/// `wide.damage`, as one that burnt does, so `homes::plan` puts nobody there again; a home that was only
/// fled may still stand and gets none.
pub fn apply_world_effects(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, fx: &[WorldEffect]) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut deaths: Vec<(PersonId, String)> = Vec::new();
    let mut moved = false;
    let unaddressed: BTreeSet<PersonId> = fx
        .iter()
        .filter_map(|e| if let WorldEffect::Displaced { person, .. } | WorldEffect::Fled { person, displaced: Some(_), .. } = e { Some(*person) } else { None })
        .filter(|pid| st.people.get(*pid).is_some_and(|p| p.core.alive && p.ext.address.is_none()))
        .collect();
    if !unaddressed.is_empty() {
        out.extend(crate::homes::assign_new(st, &unaddressed));
    }
    let mut fear: BTreeMap<PersonId, f64> = BTreeMap::new();
    let mut scare = |who: PersonId, x: f64| {
        let f = fear.entry(who).or_insert(0.0);
        *f = f.max(x);
    };
    for e in fx {
        match e {
            WorldEffect::Gap { from, to } => out.extend(st.gap("sim.hazards.catch_up", format!("{site:?}:{from}..{to}"))),
            // [NEW] An event that lasts is reported once per site, not at every pass it is still
            // going on (a wildfire used to fill the log with ~30 identical rows a day).
            WorldEffect::Event { event } => {
                let fresh = st.sites.get_mut(site).is_none_or(|s| s.note_hazard_event(&event.id));
                if fresh {
                    out.push(SimEvent::Hazard { site, kind: "event".to_string(), detail: event.id.clone() });
                }
            }
            WorldEffect::PlaceDamaged { event, place, damage } => {
                out.push(SimEvent::Hazard { site, kind: "place_damaged".to_string(), detail: format!("{event}:{place:?}:{}", damage.level) });
            }
            WorldEffect::PlaceBurning { event, place, .. } => out.push(SimEvent::Hazard { site, kind: "place_burning".to_string(), detail: format!("{event}:{place:?}") }),
            WorldEffect::Wound { person, wound, fresh, .. } => {
                let before = st.people.get(*person).and_then(|p| p.body.as_ref()).map_or(0, |b| b.wounds.len());
                let w = [Effect::Wound { who: ActorId::Person(*person), wound: wound.clone() }];
                match apply_effects(st, or, &w, None, at) {
                    Ok(ev) => out.extend(ev),
                    Err(err) => out.extend(st.gap("sim.hazards.wound", format!("{person:?}:{err}"))),
                }
                // the body row the wound became (none for a severity-0 wound or a person without a body)
                if let Some(b) = st.people.get(*person).and_then(|p| p.body.as_ref()).filter(|_| *fresh) {
                    if b.wounds.len() > before {
                        if let Some(bw) = b.wounds.last() {
                            scare(*person, we_body::arousal::threat_level(&we_body::arousal::ThreatKind::Strike(bw), &b.phys, b.blood_volume_l(), &or.body));
                        }
                    }
                }
            }
            WorldEffect::Threat { person, lethality, .. } => scare(*person, 100.0 * lethality),
            WorldEffect::Death { person, cause, .. } => deaths.push((*person, death_code(*cause))),
            // He ran from a burning place that is not his home: he still has one.
            WorldEffect::Fled { event, person, displaced: None } => out.push(SimEvent::Hazard { site, kind: "fled".to_string(), detail: format!("{event}:{person:?}") }),
            WorldEffect::Displaced { person, displaced, .. } | WorldEffect::Fled { person, displaced: Some(displaced), .. } => {
                let cause = format!("{:?}", displaced.cause).to_lowercase();
                let known = st.people.get(*person).and_then(|p| p.ext.displaced.as_ref()).filter(|d| d.home.is_some() && d.home == displaced.home).map(|d| d.from);
                let first = known.is_none();
                let Some(from) = known.or_else(|| st.people.get(*person).and_then(|p| address_of_home(or, st.seed, p, displaced.home))) else {
                    out.extend(st.gap("sim.hazards.displaced", format!("{person:?}:no address")));
                    continue;
                };
                if matches!(e, WorldEffect::Displaced { .. }) {
                    if let Some(s) = st.sites.get_mut(site) {
                        // the effect itself says the home is uninhabitable; the ledger knows how badly
                        let level = displaced.home.and_then(|h| hz::damage_of(&s.hazards, h)).map_or(hz::DISPLACE_LEVEL, |d| d.level.max(hz::DISPLACE_LEVEL));
                        let key = from.to_string();
                        if s.wide.damage.get(&key).is_none_or(|d| d.level < level) {
                            s.wide.damage.insert(key, crate::wide::Damage { level, day, cause: cause.clone() });
                            moved = true;
                        }
                    }
                }
                if first {
                    if let Some(p) = st.people.get_mut(*person) {
                        p.ext.displaced = Some(crate::wide::Displaced { day, cause: cause.clone(), from, home: displaced.home });
                        p.ext.home = displaced.home.or(p.ext.home);
                    }
                    moved = true;
                    out.push(SimEvent::Displaced { who: *person, cause });
                }
            }
            WorldEffect::PriceShock { shock } => out.push(SimEvent::Hazard { site, kind: "price_shock".to_string(), detail: format!("{:?}:{}", shock.good, shock.factor) }),
            WorldEffect::PriceShockEnded { good } => out.push(SimEvent::Hazard { site, kind: "price_shock_ended".to_string(), detail: format!("{good:?}") }),
            WorldEffect::Rumour { cause, .. } => {
                let kind = format!("{cause:?}").to_lowercase();
                out.extend(crate::wide::rumor(st, site, &kind, day, RUMOUR_IMPORTANCE, at));
            }
        }
    }
    out.extend(apply_deaths(st, &deaths, at));
    if moved {
        out.extend(crate::homes::assign(st));
    }
    out.extend(frighten(st, or, at, "local", fear));
    out
}

/// Share of the cataclysm day hazard a person meets in an indoor place \[NEW\] \[unverified\]
/// (p5 8.6 shelter: a common house shelters less than `Shelter::reinforced`).
pub const HOME_SHELTER: f64 = 0.7;

/// What the cataclysm schedule does at a site over one window, from one scan
/// (`CataclysmWorld::day_at`): the exposure over the window and every node acting at the site at any
/// time of it, including those that need not kill (ash fall, crop failure, light shaking) and those
/// shorter than the window (requests/we-sim.md 21, 25).
struct CataclysmScan {
    exposure: Vec<Exposure>,
    acting: BTreeMap<String, ActiveNode>,
}

impl CataclysmScan {
    /// The window `[from, to]` in open air at a point. Cataclysm time is Julian years since the world
    /// epoch (C4, `cataclysm::years_of`); nothing is asked about the time before it.
    fn over(cw: &CataclysmWorld, epoch: &Epoch, (lat, lon): (f64, f64), from: Instant, to: Instant) -> Result<CataclysmScan, QueryError> {
        let (t0, t1) = (years_of(epoch, from).max(0.0), years_of(epoch, to));
        let x = cw.day_at(lat, lon, t0, t1, Detail::Near, &Shelter::default())?;
        Ok(CataclysmScan { exposure: x.exposure, acting: x.acting.into_iter().map(|a| (a.node.clone(), a)).collect() })
    }
    /// The nodes that act without killing.
    fn quiet(&self) -> impl Iterator<Item = &ActiveNode> {
        self.acting.values().filter(move |a| !self.exposure.iter().any(|x| x.node == a.node))
    }
    /// The nodes that can kill, with a usable hazard.
    fn lethal(&self) -> impl Iterator<Item = &Exposure> {
        self.exposure.iter().filter(|x| x.integrated_hazard.is_finite() && x.integrated_hazard >= 0.0)
    }
    /// The integrated hazard of all nodes and the death cause it stands for, the node kind with the
    /// largest share of it. None = nothing can kill.
    fn toll(&self) -> Option<(f64, String)> {
        let mut total = 0.0;
        let mut by_kind: BTreeMap<String, f64> = BTreeMap::new();
        for x in self.lethal() {
            total += x.integrated_hazard;
            *by_kind.entry(format!("cataclysm:{:?}", x.kind).to_lowercase()).or_insert(0.0) += x.integrated_hazard;
        }
        let (cause, _) = by_kind.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))?;
        (total > 0.0).then_some((total, cause))
    }
}

/// The row of a cataclysm node that is new at a site.
fn onset_row(site: SiteId, node: &str, kind: NodeKind, channel: HazardChannel) -> SimEvent {
    SimEvent::Hazard { site, kind: "cataclysm".to_string(), detail: format!("{node}:{kind:?}:{channel:?}").to_lowercase() }
}

/// Food shock: the strongest food-channel node of `acting` sets the grain price factor of the site.
/// The row of a change of the factor, if there is one.
fn set_cataclysm_price<'a>(st: &mut WorldState, site: SiteId, acting: impl Iterator<Item = &'a ActiveNode>) -> Option<SimEvent> {
    let food = acting.filter(|a| is_food_channel(a.channel)).map(|a| a.level).filter(|l| l.is_finite() && *l > 0.0).fold(0.0f64, f64::max);
    let factor = cataclysm_grain_factor(food);
    let s = st.sites.get_mut(site)?;
    if (factor - s.cataclysm_price).abs() <= 1e-9 {
        return None;
    }
    s.cataclysm_price = factor;
    let (kind, detail) = if factor > 1.0 { ("cataclysm_price", format!("grain:{factor:.3}")) } else { ("cataclysm_price_ended", "grain".to_string()) };
    Some(SimEvent::Hazard { site, kind: kind.to_string(), detail })
}

/// \[NEW\] The share of a cataclysm day's hazard a resident meets (DECISIONS 65): `HOME_SHELTER` for the part of the
/// `window` he was in an indoor place of the site, all of it for the rest (outdoors, on the road, between two
/// sites, in an unknown place). The window is that of a day people were stepped through; None = nobody moved
/// them, they were at home all the time. The second value: he was in no known place for a part of it.
fn shelter_over(st: &WorldState, graph: Option<&PlaceGraph>, places: &[SitePlace], pid: PersonId, day: LocalDay, window: Option<(Instant, Instant)>) -> (f64, bool) {
    let stand = |when: Option<Instant>| match stand_of(st, graph, places, pid, day, when) {
        Stand::In(spot) => (spot.indoor, false),
        Stand::Road | Stand::Away => (false, false),
        Stand::Unknown => (false, true),
    };
    let (indoor, unknown) = match window {
        None => {
            let (indoor, unknown) = stand(None);
            (if indoor { 1.0 } else { 0.0 }, unknown)
        }
        Some((from, to)) => {
            let mut starts = vec![from];
            starts.extend(st.whereabouts.moves_between(ActorId::Person(pid), from, to));
            let ends = starts[1..].iter().copied().chain([to]);
            let (mut roofed, mut lost) = (0, false);
            for (a, b) in starts.iter().zip(ends) {
                let (indoor, unknown) = stand(Some(*a));
                roofed += if indoor { b.since(*a).as_ms() } else { 0 };
                lost |= unknown;
            }
            (roofed as f64 / to.since(from).as_ms().max(1) as f64, lost)
        }
    };
    (1.0 - indoor * (1.0 - HOME_SHELTER), unknown)
}

/// Chance to die of an integrated open-air hazard behind a shelter that lets `shelter` of it through.
fn p_death(hazard: f64, shelter: f64) -> f64 {
    1.0 - we_core::math::exp(-(hazard * shelter))
}

/// One roll of `roll`, keyed by the person, for each living resident no scene holds, against the
/// integrated hazard `total` times the shelter of the `window` (`shelter_over`): the person, the shelter and
/// whether they die. The second value: who was in no known place (`no_place_gaps`), so no roof is assumed.
fn roll_cataclysm(st: &WorldState, graph: Option<&PlaceGraph>, site: SiteId, day: LocalDay, window: Option<(Instant, Instant)>, total: f64, roll: Stream) -> (Vec<(PersonId, f64, bool)>, BTreeSet<PersonId>) {
    let places = site_places(st, graph, site, day);
    let mut unplaced = BTreeSet::new();
    let mut rolls = Vec::new();
    for (pid, _) in st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site && p.scene_held.is_none()) {
        let (shelter, unknown) = shelter_over(st, graph, &places, pid, day, window);
        if unknown {
            unplaced.insert(pid);
        }
        rolls.push((pid, shelter, roll.unit(pid) < p_death(total, shelter)));
    }
    (rolls, unplaced)
}

/// Steps the cataclysm consequences of one local day at a site (p5 8.6, s10 6.1) \[NEW\]: the
/// integrated hazard of every acting node over the day (`CataclysmWorld::exposure` on `[t0, t1]`,
/// open-air shelter) gives the onsets of nodes reaching the site (reported once each, as
/// `Hazard { kind: "cataclysm" }`), and each living resident not held by a scene dies with one keyed
/// roll against `1 - exp(-H)` (H times `HOME_SHELTER` for the part of the day he was in an indoor place of the
/// site, `shelter_over`; no shelter outdoors, on the road or in an unknown place, the last with
/// `NO_PLACE_GAP`). The cause is the node kind with the largest integrated hazard; who survives the roll
/// is frightened by the chance of death from the nodes new at the site (`frighten`, spec-mind-perc:F4): a node that goes on for years
/// frightens at its onset, not again every midnight. A node is new on the local day it arrives and,
/// when it arrives in the second half of that day, on the next day too: whatever the clock time of
/// its start, people meet the fear of at least its first half day, or of all of a shorter node. No
/// schedule = nothing happens (a world without cataclysms is a valid configuration); a failed query
/// is a gap.
pub fn cataclysm_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let lived = was_lived(st, site, at);
    cataclysm_day_as(st, or, site, day, at, lived)
}

/// `cataclysm_day` for a caller that knows whether the people of the site were stepped through the day (`lived`).
pub(crate) fn cataclysm_day_as(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, lived: bool) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(cw) = or.cataclysm.as_ref() else { return out };
    let Some(s) = st.sites.get(site) else { return out };
    let (point, day_min) = ((s.lat, s.lon), i64::from(s.day_min));
    let mut seen = s.cataclysm_seen.clone();
    let day_start = at.saturating_add(Span::minutes(-day_min));
    let scan = match CataclysmScan::over(cw, &st.epoch, point, day_start, at) {
        Ok(x) => x,
        Err(e) => {
            out.extend(st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}")));
            return out;
        }
    };
    for a in scan.quiet() {
        if seen.insert(a.node.clone()) {
            out.push(onset_row(site, &a.node, a.kind, a.channel));
        }
    }
    out.extend(set_cataclysm_price(st, site, scan.acting.values()));
    for x in scan.lethal() {
        if seen.insert(x.node.clone()) {
            out.push(onset_row(site, &x.node, x.kind, x.channel));
        }
    }
    // Keep only nodes still acting so the set does not grow without bound.
    seen.retain(|n| scan.acting.contains_key(n) || scan.exposure.iter().any(|x| x.node == *n));
    if let Some(s) = st.sites.get_mut(site) {
        s.cataclysm_seen = seen;
    }
    let Some((total, cause)) = scan.toll() else { return out };
    // The part of `total` from new nodes: those that did not act yet at the noon before this day
    // began. The world has no time before its epoch: what acts there arrives with it.
    let noon = years_of(&st.epoch, at.saturating_add(Span::minutes(-day_min - day_min / 2)));
    let onset: f64 = scan.lethal().filter(|x| noon < 0.0 || x.start > noon).map(|x| x.integrated_hazard).sum();
    let roll = crate::det::stream(st.seed, crate::det::D_WIDE).sub("cataclysm").sub(site).sub(day);
    let mut deaths = Vec::new();
    let mut fear = Vec::new();
    let (rolls, unplaced) = roll_cataclysm(st, or.place_graph(site), site, day, lived.then_some((day_start, at)), total, roll);
    for (pid, shelter, dies) in rolls {
        if dies {
            deaths.push((pid, cause.clone()));
        } else if onset > 0.0 {
            fear.push((pid, 100.0 * p_death(onset, shelter)));
        }
    }
    out.extend(no_place_gaps(st, site, unplaced));
    out.extend(apply_deaths(st, &deaths, at));
    out.extend(frighten(st, or, at, "cataclysm", fear));
    out
}

/// \[NEW\] (ARCHITECTURE.md 7.2, goldens:G6) The planetary tier of a site nobody simulates day by day: the
/// cataclysm consequences of `(from, to]`, by the rules of `cataclysm_day` over a whole window instead of
/// a day. Meant for one standard year per call; a longer window is settled year by year of the timeline,
/// so cutting it at a year boundary changes nothing. The windows of a site must follow each other without
/// overlap, those of `cataclysm_day` included: each brings the hazard of all its time.
///
/// Per year (or part of one) there is one scan of the schedule. A node new at the site is reported once,
/// at the instant it arrives there (`from` when it acted before the window). The food shock sets the
/// grain price factor to its value at the end of the window, and only the nodes still acting then stay in
/// `cataclysm_seen`: the next window neither reports them again nor loses them. Each living resident no
/// scene holds dies at the end of the window with one roll against `1 - exp(-H)` (sheltered as in
/// `cataclysm_day`: nobody moves the people of such a site, so they are at home), keyed by the site, the
/// window (its first minute, so two parts of one year never share a draw) and the person. Who dies of
/// age by then is left to `life::settle_deaths`. Nobody is frightened: the events are long past when
/// anybody can act again. The rows come in ascending time order.
pub(crate) fn cataclysm_span(st: &mut WorldState, or: &WorldOracles, site: SiteId, from: Instant, to: Instant) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    let Some(cw) = or.cataclysm.as_ref() else { return out };
    let mut start = from;
    while start < to {
        let year_end = Instant::at_minute((start.year() + 1).saturating_mul(MINUTES_PER_YEAR));
        let end = year_end.min(to);
        out.extend(cataclysm_window(st, or, cw, site, start, end));
        start = end;
    }
    out
}

/// One window of `cataclysm_span`.
fn cataclysm_window(st: &mut WorldState, or: &WorldOracles, cw: &CataclysmWorld, site: SiteId, from: Instant, to: Instant) -> Vec<(Instant, SimEvent)> {
    let mut out: Vec<(Instant, SimEvent)> = Vec::new();
    let Some(s) = st.sites.get(site) else { return out };
    let (lat, lon) = (s.lat, s.lon);
    // The local day that ends at `to` or is under way then: the homes of that day shelter the people.
    let last_day = s.clock(st.epoch).local(to.saturating_add(Span::ms(-1))).day;
    let mut seen = s.cataclysm_seen.clone();
    let t1 = years_of(&st.epoch, to);
    // The scan gives the highest level of a node in the window; what acts at its end, and how
    // strongly, is a question about that one instant.
    let asked = CataclysmScan::over(cw, &st.epoch, (lat, lon), from, to).and_then(|scan| Ok((scan, cw.acting(lat, lon, t1, t1, Detail::Near, None)?)));
    let (scan, last) = match asked {
        Ok(x) => x,
        Err(e) => {
            out.extend(st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}")).map(|e| (to, e)));
            return out;
        }
    };
    let epoch = st.epoch;
    // An arrival too far back for the timeline lies before the window like any other.
    let stamp = |start: f64| epoch.instant_at_seconds(start * JULIAN_YEAR_SECONDS).unwrap_or(from).clamp(from, to);
    for a in scan.quiet() {
        if seen.insert(a.node.clone()) {
            let arrival = arrival_of(cw, &a.node, lat, lon);
            if arrival.is_none() {
                out.extend(st.gap("sim.hazards.cataclysm", format!("{}:no arrival", a.node)).map(|e| (from, e)));
            }
            out.push((arrival.map_or(from, stamp), onset_row(site, &a.node, a.kind, a.channel)));
        }
    }
    for x in scan.lethal() {
        if seen.insert(x.node.clone()) {
            out.push((stamp(x.start), onset_row(site, &x.node, x.kind, x.channel)));
        }
    }
    out.sort_by_key(|(t, _)| *t);
    out.extend(set_cataclysm_price(st, site, last.iter()).map(|e| (to, e)));
    seen.retain(|n| last.iter().any(|a| a.node == *n));
    if let Some(s) = st.sites.get_mut(site) {
        s.cataclysm_seen = seen;
    }
    let Some((total, cause)) = scan.toll() else { return out };
    let roll = crate::det::stream(st.seed, crate::det::D_WIDE).sub("cataclysm_span").sub(site).sub(from.minute().0);
    let (rolls, unplaced) = roll_cataclysm(st, or.place_graph(site), site, last_day, None, total, roll);
    out.extend(no_place_gaps(st, site, unplaced).into_iter().map(|e| (to, e)));
    let deaths: Vec<(PersonId, String)> = rolls
        .into_iter()
        .filter(|(pid, _, dies)| *dies && st.people.get(*pid).is_some_and(|p| p.core.dies > to))
        .map(|(pid, _, _)| (pid, cause.clone()))
        .collect();
    out.extend(apply_deaths(st, &deaths, to).into_iter().map(|e| (to, e)));
    out
}

/// Arrival of a node at a point, Julian years since the world epoch, as `Exposure.start` has it for the
/// nodes that can kill: its start plus the travel delay, which does not depend on the coast or the height
/// of the point. None = the schedule has no such node.
fn arrival_of(cw: &CataclysmWorld, node: &str, lat: f64, lon: f64) -> Option<f64> {
    let (event, _) = node.rsplit_once('/')?;
    let chain = cw.chain(&event.parse::<EventId>().ok()?)?;
    let n = chain.nodes.iter().chain(chain.aftershocks.iter()).find(|n| n.id == node)?;
    let anywhere = QuerySite { coast_km: 0.0, elev_m: 0.0 };
    let (_, _, delay) = field_at(&n.field, n.lat, n.lon, lat, lon, anywhere, cw.planet().radius_km, cw.planet().g);
    Some(n.t_start + delay)
}

/// Largest extra grain price share a cataclysm food shock adds \[NEW\] \[unverified\]: x3 at most
/// (historic famine years, e.g. 1816, saw grain prices two to three times normal).
pub const CATACLYSM_GRAIN_MAX: f64 = 2.0;

/// Channels that hit the harvest \[NEW\].
pub fn is_food_channel(c: HazardChannel) -> bool {
    use HazardChannel as C;
    matches!(c, C::CropFailure | C::Drought | C::Hunger | C::Ash | C::Cooling)
}

/// Grain price factor of a food-channel level \[NEW\]: 1 + MAX * (1 - exp(-level)).
pub fn cataclysm_grain_factor(level: f64) -> f64 {
    if !(level.is_finite() && level > 0.0) {
        return 1.0;
    }
    1.0 + CATACLYSM_GRAIN_MAX * (1.0 - we_core::math::exp(-level))
}

/// Grain price factor of a site today (1 when there is no open shock): the local hazard shock times
/// the cataclysm food shock. No purchase reads it yet: the household prices of we-mind are shares of
/// the reference income (`person::money::unit_price`), so a shock is stored and logged, but nobody
/// pays more for food (requests/we-sim.md 39).
pub fn grain_price_factor(st: &WorldState, site: SiteId) -> f64 {
    let local = st.sites.get(site).and_then(|s| s.hazards.prices.get(&hz::Good::Grain)).map(|p| p.factor).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(1.0);
    let cat = st.sites.get(site).map(|s| s.cataclysm_price).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(1.0);
    local * cat
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::oracles::{GraphRoads, WeatherSample};
    use crate::tests::{oracles, site_a, spot, world, Mild, Stormy};
    use std::sync::Arc;
    use we_contracts::effect::WoundSpec;
    use we_contracts::scales::{Light, PlaceKind, WoundKind};
    use we_core::scale::BodyPart;
    use we_hazards::cataclysm::{ForcedEventSpec, Kind, PlanetInput, PowerLaw, RateInjection, Region, WorldOptions};
    use we_planet::Biome;

    #[test]
    fn simulated_footprint_is_the_plots_of_the_residents() {
        let area = |residents: usize| {
            let r = sim_footprint_km(residents);
            core::f64::consts::PI * r * r
        };
        for residents in [1usize, 5, 3_000, 330_000] {
            let want = residents as f64 / SETTLED_PER_KM2;
            assert!((area(residents) / want - 1.0).abs() < 1e-12, "{residents} residents: {} km2, want {want}", area(residents));
        }
        assert!(sim_footprint_km(5) > sim_footprint_km(1) && sim_footprint_km(330_000) > sim_footprint_km(5));
        // nobody materialised: the disc of one plot, never a zero area
        assert_eq!(sim_footprint_km(0), sim_footprint_km(1));
    }

    /// Mild days without any storm: the stepper itself brings no harm.
    struct Calm;
    impl WeatherOracle for Calm {
        fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
            Mild.at(lat, lon, at)
        }
        fn hazard_hours(&self, _lat: f64, _lon: f64, _start: Instant, hours: u32) -> Option<Vec<HazardHour>> {
            Some(vec![HazardHour::calm(15.0, 60.0); hours as usize])
        }
        fn month_climate(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<MonthClimate> {
            Some(MonthClimate { precip_mm: 60.0, norm_precip_mm: 60.0, spi3: 0.0 })
        }
    }

    /// A medieval village (timber houses) in calm weather, each resident in a home place of its own.
    fn calm_village(seed: u64) -> (WorldState, WorldOracles, Vec<PersonId>) {
        let mut or = WorldOracles::bare();
        or.weather = Some(Arc::new(Calm));
        let (mut st, _) = world(seed, &or);
        let s = st.sites.get_mut(site_a()).expect("site");
        s.hazard_site = Some(hz::Site::flat(Biome::Grassland));
        s.tech = TechTier::Medieval;
        let ids = st.residents(site_a());
        for (i, pid) in ids.iter().enumerate() {
            live_in(&mut st, &[*pid], PlaceId(900 + i as u64));
        }
        (st, or, ids)
    }

    fn today(st: &WorldState) -> LocalDay {
        st.sites.get(site_a()).expect("site").clock(st.epoch).local(st.now).day
    }

    fn end_of(st: &WorldState, day: LocalDay) -> Instant {
        st.sites.get(site_a()).expect("site").clock(st.epoch).day_start(LocalDay(day.0 + 1))
    }

    fn clock_start(st: &WorldState, day: LocalDay) -> Instant {
        end_of(st, LocalDay(day.0 - 1))
    }

    /// Puts a quake that brings every timber house down at 10:00 of local day `day` into the ledger.
    fn quake(st: &mut WorldState, day: LocalDay) {
        let s = st.sites.get_mut(site_a()).expect("site");
        let start = day.0 * i64::from(s.day_min) + 600;
        let data = hz::HazardKind::Quake { mw: 6.5, dist_km: 10.0, mmi: 7.0, collapse: 1.0, main: true, level: 2 };
        s.hazards.events.push(hz::HazardEvent { id: format!("quake.d{}.test", day.0), day: day.0, minute: 600, dur_min: 1, near: true, start, data });
    }

    fn fear_at(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> f64 {
        st.people.get(pid).expect("p").mind.fear.at(at.minute().0, &or.mind.morale)
    }

    fn body(st: &mut WorldState, pid: PersonId) -> &mut we_body::body::Body {
        st.people.get_mut(pid).and_then(|p| p.body.as_mut()).expect("body")
    }

    fn crush(bleed_ml_min: f64) -> WoundSpec {
        WoundSpec { id: None, part: Some(BodyPart::LeftLeg), kind: WoundKind::Crush, severity: 4, bleed_ml_min, dirty_water: false }
    }

    /// The s06 threat level of the newest wound of a person, as the fear store keeps it.
    fn wound_threat(st: &WorldState, or: &WorldOracles, pid: PersonId) -> f64 {
        let b = st.people.get(pid).and_then(|p| p.body.as_ref()).expect("body");
        let w = b.wounds.last().expect("wound");
        we_mind::mind::morale::round3(we_body::arousal::threat_level(&we_body::arousal::ThreatKind::Strike(w), &b.phys, b.blood_volume_l(), &or.body))
    }

    fn has_gap(ev: &[SimEvent], prefix: &str) -> bool {
        ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with(prefix)))
    }

    /// Review pass 1: a quake of a day the stepper missed brings the houses down when it is caught up,
    /// but nobody is frightened by it days later; the same quake on the settled day does frighten.
    #[test]
    fn a_catch_up_brings_harm_but_no_fear_of_old_events() {
        let run = |quake_day: i64| {
            let (mut st, or, ids) = calm_village(61);
            let d0 = today(&st);
            let at = end_of(&st, d0);
            local_day(&mut st, &or, site_a(), d0, at);
            quake(&mut st, LocalDay(d0.0 + quake_day));
            let last = LocalDay(d0.0 + 10);
            let at = end_of(&st, last);
            local_day(&mut st, &or, site_a(), last, at);
            let alive: Vec<PersonId> = ids.into_iter().filter(|p| st.people.get(*p).is_some_and(|p| p.core.alive)).collect();
            assert!(!alive.is_empty());
            assert!(alive.iter().all(|p| st.people.get(*p).is_some_and(|p| p.ext.displaced.is_some())), "every house came down");
            alive.into_iter().map(|p| fear_at(&st, &or, p, at)).collect::<Vec<f64>>()
        };
        let old = run(1);
        assert!(old.iter().all(|f| *f == 0.0), "{old:?}");
        let fresh = run(10);
        assert!(fresh.iter().all(|f| *f > 0.0), "{fresh:?}");
    }

    /// The grain demand elasticity of the config sets the price factor of a drought in the ledger (what
    /// people pay does not follow it yet, see `grain_price_factor`); one that is no demand elasticity
    /// (not negative) is never replaced by the default: it is a gap, reported once, and the hazards of the
    /// day are not stepped.
    #[test]
    fn the_configured_elasticity_prices_a_drought() {
        let run = |elasticity: Option<f64>| {
            let (mut st, mut or, _) = calm_village(69);
            or.cfg.hazards.grain_demand_elasticity = elasticity;
            let day = today(&st);
            let s = st.sites.get_mut(site_a()).expect("site");
            let start = day.0 * i64::from(s.day_min);
            let data = hz::HazardKind::Drought { loss: 0.5, spi3: -2.0 };
            s.hazards.events.push(hz::HazardEvent { id: "drought.test".into(), day: day.0, minute: 0, dur_min: 1440, near: true, start, data });
            let at = end_of(&st, day);
            let ev = local_day(&mut st, &or, site_a(), day, at);
            (grain_price_factor(&st, site_a()), has_gap(&ev, "sim.hazards.config"))
        };
        // half the harvest lost: 0.5^(1/-0.6) = 3.17, and 0.5^(1/-0.3) = 10.08 by default
        let (set, gap) = run(Some(-0.6));
        assert!((set - 3.1748).abs() < 1e-3 && !gap, "{set}");
        let (default, gap) = run(None);
        assert!((default - 10.0794).abs() < 1e-3 && !gap, "{default}");
        assert_eq!(run(Some(0.3)), (1.0, true));
    }

    /// Review pass 1: a hazard wound never takes the id of a wound still open. The older wound stays,
    /// and the new one frightens by its own threat level.
    #[test]
    fn a_hazard_wound_keeps_the_open_wounds_and_frightens() {
        let or = oracles(false);
        let (mut st, _) = world(62, &or);
        let me = st.residents(site_a())[0];
        // two wounds, the first one healed: one is open
        for _ in 0..2 {
            assert!(crate::daily::wound_body(body(&mut st, me), &WoundSpec { severity: 2, ..crush(0.0) }));
        }
        body(&mut st, me).wounds.remove(0);
        let open = body(&mut st, me).wounds[0].id;
        let (day, at) = (today(&st), st.now);
        apply_world_effects(&mut st, &or, site_a(), day, at, &[WorldEffect::Wound { event: "quake.test".into(), person: me, wound: crush(9.0), fresh: true }]);
        let ids: Vec<_> = body(&mut st, me).wounds.iter().map(|w| w.id).collect();
        assert!(ids.len() == 2 && ids[0] == open && ids[1] != open, "{ids:?}");
        let (fear, want) = (fear_at(&st, &or, me, at), wound_threat(&st, &or, me));
        assert!(want > 0.0 && (fear == want || fear == 90.0), "fear {fear}, wound {want}");
    }

    /// Review pass 1: the fear is that of the strongest threat, the event's lethality or the wound; a
    /// wound of an earlier day adds none.
    #[test]
    fn the_stronger_of_event_and_wound_frightens() {
        let or = oracles(false);
        let run = |lethality: f64, fresh: bool| -> (f64, f64) {
            let (mut st, _) = world(63, &or);
            let me = st.residents(site_a())[0];
            let (day, at) = (today(&st), st.now);
            let fx = [
                WorldEffect::Threat { event: "slide.test".into(), person: me, lethality },
                WorldEffect::Wound { event: "slide.test".into(), person: me, wound: crush(9.0), fresh },
            ];
            apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
            (fear_at(&st, &or, me, at), wound_threat(&st, &or, me))
        };
        // 0.1 is under the d100 resolution: never rolled, so never a panic
        let (fear, wound) = run(0.001, true);
        assert!(wound > 0.1 && wound < 50.0 && (fear == wound || fear == 90.0), "fear {fear}, wound {wound}");
        assert_eq!(run(0.001, false).0, 0.1, "an old wound");
        let (fear, _) = run(0.5, true);
        assert!(fear == 50.0 || fear == 90.0, "fear {fear}");
    }

    /// Review pass 1: a person with a body whose character sheet cannot be built is a gap, not a
    /// silent skip of the fear save; a person without a body has nothing to roll.
    #[test]
    fn a_fear_save_without_a_sheet_is_a_gap() {
        let or = oracles(false);
        let (mut st, ids) = world(64, &or);
        let at = st.now;
        st.people.get_mut(ids[0]).and_then(|p| p.econ.job.as_mut()).expect("a cook has a job").years = Some(-1.0);
        let ev = frighten(&mut st, &or, at, "test", [(ids[0], 10.0)]);
        assert!(has_gap(&ev, "sim.hazards.fear:"), "{ev:?}");
        assert_eq!(fear_at(&st, &or, ids[0], at), 10.0, "the threat itself still counts");
        st.people.get_mut(ids[3]).expect("p").body = None;
        let ev = frighten(&mut st, &or, at, "test", [(ids[3], 10.0)]);
        assert!(!has_gap(&ev, "sim.hazards"), "{ev:?}");
        assert_eq!(fear_at(&st, &or, ids[3], at), 10.0);
    }

    /// Review pass 1: a config without a panic level cannot turn the panic off unnoticed.
    #[test]
    fn a_missing_panic_level_is_a_gap() {
        let run = |or: &WorldOracles| {
            let (mut st, _) = world(65, or);
            let (at, ids) = (st.now, st.residents(site_a()));
            let mut ev = Vec::new();
            for k in 0..40 {
                for who in &ids {
                    st.people.get_mut(*who).expect("p").mind.fear = Default::default();
                }
                ev.extend(frighten(&mut st, or, at, &format!("k{k}"), ids.iter().map(|p| (*p, 50.0))));
            }
            has_gap(&ev, "sim.hazards.fear_level")
        };
        let mut or = oracles(false);
        assert!(!run(&or));
        or.body.cfg.arousal_fear_level.remove(&FearState::Panic);
        assert!(run(&or));
    }

    /// Review pass 1 (spec-body-env:SPEC5-05): the address of the residents, not the site, says whether
    /// a home is a house or a flat, for the daily pass and for the scene, which takes its class from the
    /// same rows; a home whose residents have no address has the site's housing.
    #[test]
    fn a_home_is_a_flat_or_a_house_by_its_address() {
        let (mut st, _, ids) = calm_village(66);
        let hsite = hz::Site::flat(Biome::Grassland);
        for urban in [true, false] {
            st.sites.get_mut(site_a()).expect("site").urban = urban;
            for (pid, address) in [(ids[0], Some(Address { street: 1, house: 2, flat: None })), (ids[1], Some(Address { street: 1, house: 3, flat: Some(4) })), (ids[2], None)] {
                st.people.get_mut(pid).expect("p").ext.address = address;
            }
            let places = home_places(&st, None, site_a(), TechTier::Modern, &hsite);
            let class = |home: u64| places.iter().find(|p| p.id == PlaceId(home)).expect("home").class;
            let of = |flat: bool| if flat { BuildingClass::Concrete } else { BuildingClass::Masonry };
            for (home, flat) in [(900, false), (901, true), (902, urban)] {
                assert_eq!(class(home), of(flat), "home {home}, urban {urban}");
            }
        }
    }

    /// Review pass 1 (spec-body-env:SPEC5-05): turf walls follow the cold season (s09 3.2), not the
    /// annual mean: a village on cold wet grassland lives in earthen houses.
    #[test]
    fn a_cold_winter_makes_turf_houses() {
        let mut cold = hz::Site::flat(Biome::Grassland);
        (cold.t_mean_c, cold.precip_mm, cold.t_cold_c) = (3.0, 400.0, -15.0);
        assert_eq!(building_class(TechTier::Medieval, &cold, false).0, BuildingClass::Earthen);
        cold.t_cold_c = -5.0;
        assert_eq!(building_class(TechTier::Medieval, &cold, false).0, BuildingClass::Timber);
    }

    /// Review pass 1: an epidemic that goes on for two years frightens the residents on the day it
    /// reaches them, not again every midnight with a new fear event each.
    #[test]
    fn a_lasting_cataclysm_frightens_at_its_onset_only() {
        use we_hazards::cataclysm::{example_planet, years_of, CataclysmWorld, Detail, ForcedEventSpec, Kind, Shelter};
        let mut or = oracles(false);
        let (mut st, _) = world(67, &or);
        let planet = example_planet(3, 8e9, 48);
        let source = planet.regions[20].clone();
        {
            // the epidemic starts at the site: no arrival delay
            let s = st.sites.get_mut(site_a()).expect("site");
            (s.lat, s.lon) = (source.lat, source.lon);
        }
        let d0 = today(&st);
        // one hour into the first whole local day
        let start = years_of(&st.epoch, end_of(&st, d0).saturating_add(we_core::time::Span::minutes(60)));
        let spec = ForcedEventSpec::new(Kind::Pandemic, start).with_scale(5).num("mortality", 0.3).num("r0", 2.5).num("duration_years", 2.0).text("region", &source.id);
        let cw = Arc::new(CataclysmWorld::new(3, planet, vec![], vec![spec]).expect("cataclysm world"));
        or.cataclysm = Some(cw.clone());
        let mut lasting = 0;
        for d in 1..=8 {
            let day = LocalDay(d0.0 + d);
            let at = end_of(&st, day);
            let ev = cataclysm_day(&mut st, &or, site_a(), day, at);
            let onset = ev.iter().any(|e| matches!(e, SimEvent::Hazard { kind, .. } if kind == "cataclysm"));
            let scared: BTreeSet<PersonId> = ev.iter().filter_map(|e| if let SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) = e { Some(f.pid) } else { None }).collect();
            if d == 1 {
                let alive: BTreeSet<PersonId> = st.residents(site_a()).into_iter().collect();
                assert!(onset && !alive.is_empty() && scared == alive, "everybody is frightened at the onset: {ev:?}");
            } else if !onset {
                assert!(scared.is_empty(), "day {d}: {ev:?}");
                let day_at = cw.day_at(source.lat, source.lon, years_of(&st.epoch, clock_start(&st, day)), years_of(&st.epoch, at), Detail::Near, &Shelter::default()).expect("day");
                lasting += usize::from(day_at.exposure.iter().any(|x| x.integrated_hazard > 1e-4));
            }
        }
        assert!(lasting > 0, "the epidemic goes on killing after its onset");
    }

    /// Review pass 1: a deadly node of one day that starts minutes before local midnight, or at
    /// midnight itself, does its harm on the next day and frightens the survivors of that day.
    #[test]
    fn a_short_cataclysm_that_crosses_midnight_frightens() {
        use we_core::time::Span;
        use we_hazards::cataclysm::{example_planet, years_of, CataclysmWorld, ForcedEventSpec, Kind, Shelter};
        let planet = example_planet(3, 8e9, 48);
        let (crater, lon) = (planet.regions[20].lat, planet.regions[20].lon);
        for before_midnight in [10, 0] {
            let mut or = oracles(false);
            let (mut st, _) = world(68, &or);
            st.sites.get_mut(site_a()).expect("site").lon = lon;
            let first = LocalDay(today(&st).0 + 1);
            let next = LocalDay(first.0 + 1);
            let start = end_of(&st, first).saturating_add(Span::minutes(-before_midnight));
            let (t, over) = (years_of(&st.epoch, start), years_of(&st.epoch, start.saturating_add(Span::minutes(2 * 1440))));
            let spec = ForcedEventSpec::new(Kind::Impact, t).at(crater, lon).num("diameter_km", 0.3).flag("ocean", false);
            let cw = Arc::new(CataclysmWorld::new(3, planet.clone(), vec![], vec![spec]).expect("cataclysm world"));
            // so far from the crater that the blast kills 10-33% of the people
            let lat = (0..100)
                .map(|k| crater + 0.1 * f64::from(k))
                .find(|lat| {
                    let h: f64 = cw.exposure(*lat, lon, t, over, None, &Shelter::default()).expect("exposure").iter().map(|x| x.integrated_hazard).sum();
                    (0.1..0.4).contains(&h)
                })
                .expect("the blast fades with the distance");
            st.sites.get_mut(site_a()).expect("site").lat = lat;
            or.cataclysm = Some(cw);
            let at = end_of(&st, first);
            let ev = cataclysm_day(&mut st, &or, site_a(), first, at);
            assert!(ev.iter().any(|e| matches!(e, SimEvent::Hazard { kind, .. } if kind == "cataclysm")), "seen on the day it starts: {ev:?}");
            let at = end_of(&st, next);
            cataclysm_day(&mut st, &or, site_a(), next, at);
            let fear: Vec<f64> = st.residents(site_a()).into_iter().map(|p| fear_at(&st, &or, p, at)).collect();
            assert!(!fear.is_empty() && fear.iter().all(|f| *f > 5.0), "{before_midnight} min before midnight: {fear:?}");
        }
    }

    /// Review pass 1: a quake that shakes for three days frightens by the danger of a day of it, not by
    /// the hours left in the day it starts: one at 23:00 or at midnight as much as one at 01:00.
    #[test]
    fn a_quake_before_midnight_frightens_like_one_after_it() {
        use we_core::time::Span;
        use we_hazards::cataclysm::{example_planet, years_of, CataclysmWorld, ForcedEventSpec, Kind, NodeKind, Shelter, WorldOptions};
        for before_midnight in [60, 0, -60] {
            let mut or = oracles(false);
            let (mut st, _) = world(70, &or);
            for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
                live_in(&mut st, &[pid], PlaceId(900 + i as u64));
                // no composure to roll: the fear is the threat itself, never the panic floor
                st.people.get_mut(pid).expect("p").body = None;
            }
            let (lat, lon) = st.sites.get(site_a()).map(|s| (s.lat, s.lon)).expect("site");
            let first = LocalDay(today(&st).0 + 1);
            let start = end_of(&st, first).saturating_add(Span::minutes(-before_midnight));
            let (t, day_later) = (years_of(&st.epoch, start), years_of(&st.epoch, start.saturating_add(Span::minutes(1440))));
            let spec = ForcedEventSpec::new(Kind::Earthquake, t).at(lat, lon).with_scale(5).num("mw", 9.0).flag("offshore", false);
            // no aftershocks: each would bring a fear of its own
            let options = WorldOptions { aftershocks: Some(false), ..WorldOptions::default() };
            let cw = Arc::new(CataclysmWorld::with_options(3, example_planet(3, 8e9, 48), vec![], vec![spec], options).expect("cataclysm world"));
            let ex = cw.exposure(lat, lon, t, day_later, None, &Shelter::default()).expect("exposure");
            let day_hazard: f64 = ex.iter().filter(|x| x.kind == NodeKind::Earthquake).map(|x| x.integrated_hazard).sum();
            // the quake at 01:00 has 23 hours of its first day; a little less for the rounding
            let want = 100.0 * (1.0 - we_core::math::exp(-day_hazard * HOME_SHELTER * 22.9 / 24.0));
            assert!(want > 2.0, "a deadly quake: {want}");
            or.cataclysm = Some(cw.clone());
            let mut strongest: BTreeMap<PersonId, f64> = BTreeMap::new();
            // the danger at home of the worse of the two days, whole: no fear is above it
            let mut most = 0.0f64;
            for day in [first, LocalDay(first.0 + 1)] {
                let at = end_of(&st, day);
                let (t0, t1) = (years_of(&st.epoch, clock_start(&st, day)), years_of(&st.epoch, at));
                let hazard: f64 = cw.exposure(lat, lon, t0, t1, None, &Shelter::default()).expect("exposure").iter().map(|x| x.integrated_hazard).sum();
                most = most.max(100.0 * (1.0 - we_core::math::exp(-hazard * HOME_SHELTER)));
                cataclysm_day(&mut st, &or, site_a(), day, at);
                for pid in st.residents(site_a()) {
                    let fear = fear_at(&st, &or, pid, at);
                    let f = strongest.entry(pid).or_insert(0.0);
                    *f = f.max(fear);
                }
            }
            let fear: Vec<f64> = st.residents(site_a()).iter().map(|p| strongest[p]).collect();
            // the stored fear has three decimals
            assert!(!fear.is_empty() && fear.iter().all(|f| *f >= want && *f <= most + 0.001), "{before_midnight} min before midnight: want {want}..{most}, got {fear:?}");
        }
    }

    /// Review pass 1: a resident without an address yet (they came from another site) who loses the
    /// home is given one, so the loss is recorded and they are rehoused.
    #[test]
    fn a_resident_without_an_address_is_displaced_and_rehoused() {
        let (mut st, or, ids) = calm_village(61);
        for pid in &ids {
            st.people.get_mut(*pid).expect("p").ext.address = None;
        }
        let day = today(&st);
        quake(&mut st, day);
        let at = end_of(&st, day);
        let ev = local_day(&mut st, &or, site_a(), day, at);
        let alive = st.residents(site_a());
        assert!(!alive.is_empty());
        for me in alive {
            let p = st.people.get(me).expect("p");
            let lost = p.ext.displaced.as_ref().expect("the loss is recorded");
            assert!(p.ext.address.as_ref().is_some_and(|a| *a != lost.from), "{me:?} still lives in the ruin");
            assert!(ev.iter().any(|e| matches!(e, SimEvent::Displaced { who, .. } if *who == me)), "{ev:?}");
        }
        assert!(!has_gap(&ev, "sim.hazards.displaced"), "{ev:?}");
    }

    /// Review pass 1: a loss that cannot be recorded (the home plan has no address for the person) is a
    /// gap, not a `Displaced` event nothing stands behind.
    #[test]
    fn a_loss_without_any_address_is_a_gap() {
        let (mut st, or, _) = calm_village(61);
        // the head of the first in id order is itself a member of a household, placed later
        let ids = st.residents(site_a());
        for (pid, head) in [(ids[0], Some(ids[1])), (ids[1], Some(ids[2])), (ids[2], None)] {
            st.people.get_mut(pid).expect("p").core.head = head;
        }
        st.people.get_mut(ids[0]).expect("p").ext.address = None;
        let (day, at) = (today(&st), st.now);
        let displaced = hz::Displaced { day: day.0, cause: hz::HazardCause::Quake, home: Some(PlaceId(900)) };
        let ev = apply_world_effects(&mut st, &or, site_a(), day, at, &[WorldEffect::Displaced { event: "quake.test".into(), person: ids[0], displaced }]);
        assert!(has_gap(&ev, "sim.hazards.displaced:"), "{ev:?}");
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Displaced { .. })), "{ev:?}");
    }

    /// The head of `calm_village` and a wife, at one address and in the home place 900.
    fn couple(seed: u64) -> (WorldState, WorldOracles, [PersonId; 2]) {
        use crate::state::Relation;
        let (mut st, or, ids) = calm_village(seed);
        let find = |r: Relation| ids.iter().copied().find(|p| st.people.get(*p).is_some_and(|p| p.core.relation == Some(r))).expect("resident");
        let both = [find(Relation::Head), find(Relation::Mother)];
        st.people.get_mut(both[1]).expect("p").core.relation = Some(Relation::Wife);
        crate::homes::assign(&mut st);
        live_in(&mut st, &both, PlaceId(900));
        (st, or, both)
    }

    /// Gives people the home place `home` and puts them into it.
    fn live_in(st: &mut WorldState, who: &[PersonId], home: PlaceId) {
        for pid in who {
            st.people.get_mut(*pid).expect("p").ext.home = Some(home);
            st.whereabouts.remove(ActorId::Person(*pid));
            st.whereabouts.place(ActorId::Person(*pid), home, None, None).expect("placed");
        }
    }

    /// The one address of a household.
    fn shared_address(st: &WorldState, both: [PersonId; 2]) -> Address {
        let [a, b] = both.map(|p| st.people.get(p).and_then(|p| p.ext.address).expect("address"));
        assert_eq!(a, b, "the household stays together");
        a
    }

    /// A quake brings the home place `home` of `who` down: the ledger row and the effects of the stepper.
    fn fall(st: &mut WorldState, or: &WorldOracles, who: &[PersonId], home: PlaceId) -> Vec<SimEvent> {
        let (day, at, cause) = (today(st), st.now, hz::HazardCause::Quake);
        st.sites.get_mut(site_a()).expect("site").hazards.damage.insert(home, hz::PlaceDamage { level: 4, cause, day: day.0 });
        let displaced = hz::Displaced { day: day.0, cause, home: Some(home) };
        let fx: Vec<WorldEffect> = who.iter().map(|p| WorldEffect::Displaced { event: "quake.test".into(), person: *p, displaced }).collect();
        apply_world_effects(st, or, site_a(), day, at, &fx)
    }

    /// The place graph we-world would build now, taken into use: a street (place 80), a dwelling per
    /// address behind a door, and everybody registered in his home there (`register_home`).
    fn rebuild_graph(st: &mut WorldState, or: &mut WorldOracles) {
        use we_contracts::scales::LinkKind;
        use we_contracts::space::Link;
        let street = PlaceId(80);
        let mut homes: BTreeMap<PlaceId, Place> = BTreeMap::new();
        let mut home_of: Vec<(PersonId, PlaceId)> = Vec::new();
        for pid in st.residents(site_a()) {
            let p = st.people.get(pid).expect("p");
            let (id, address) = (home_place_id(st.seed, site_a(), &dwelling_key(p)), p.ext.address);
            homes.insert(id, Place { address, ..spot(id, PlaceKind::Room, Light::Indoor) });
            home_of.push((pid, id));
        }
        for (pid, home) in home_of {
            let registered = st.people.get(pid).and_then(|p| p.ext.home);
            register_home(st, pid, registered, Some(home), |h| h == street || homes.contains_key(&h));
            assert!(st.whereabouts.place_of(ActorId::Person(pid)).is_some_and(|h| h == street || homes.contains_key(&h)), "{pid:?} stands in no place of the graph");
        }
        let links = homes.keys().map(|h| Link { a: street, b: *h, kind: LinkKind::Door, length_m: Some(10.0), door_id: None }).collect();
        let places = std::iter::once(spot(street, PlaceKind::Street, Light::Outdoor)).chain(homes.into_values()).collect();
        let graph = PlaceGraph { seed: st.seed, settlement: site_a(), places, links, doors: Vec::new(), home: None, work: None };
        or.roads = Some(Arc::new(GraphRoads { graphs: [(site_a(), graph)].into_iter().collect(), opts: Default::default() }));
    }

    /// Review pass 4: a household fire elsewhere makes `homes::assign` move the widow of a dead head, who
    /// lost nothing; `ext.home` still names the old dwelling. When a quake of the same day brings that one
    /// down, the ruin is at the old address, and the new one, which stands, gets no row.
    #[test]
    fn a_home_that_falls_is_a_ruin_at_its_own_address_not_at_a_newer_one() {
        let mut cases = 0;
        for seed in 61..100 {
            let (mut st, mut or, [head, widow]) = couple(seed);
            rebuild_graph(&mut st, &mut or);
            let (day, now, old) = (today(&st), st.now, shared_address(&st, [head, widow]));
            let at = end_of(&st, day);
            let before: BTreeSet<String> = st.residents(site_a()).into_iter().map(|p| dwelling_key(st.people.get(p).expect("p"))).collect();
            apply_deaths(&mut st, &[(head, "test".to_string())], now);
            crate::wide::house_fires(&mut st, &or, site_a(), day, at, 0.5);
            let moved = st.people.get(widow).is_some_and(|p| p.core.alive && p.ext.displaced.is_none() && p.ext.address.as_ref() != Some(&old));
            if !moved {
                continue;
            }
            quake(&mut st, day);
            local_day(&mut st, &or, site_a(), day, at);
            let rows: BTreeSet<String> = st.sites.get(site_a()).expect("site").wide.damage.keys().cloned().collect();
            assert!(rows.is_subset(&before), "seed {seed}: a ruin where nobody lived: {rows:?}, homes {before:?}");
            let p = st.people.get(widow).expect("widow");
            if !p.core.alive {
                continue;
            }
            cases += 1;
            assert_eq!(p.ext.displaced.as_ref().map(|d| &d.from), Some(&old), "seed {seed}");
            assert!(damage_row(&st, &old).is_some_and(|l| l >= hz::DISPLACE_LEVEL), "seed {seed}: {old} is a ruin");
            assert!(p.ext.address.as_ref().is_some_and(|a| !rows.contains(&a.to_string())), "seed {seed}: the widow lives in a ruin");
        }
        assert!(cases > 0, "a widow moved by a fire elsewhere lives through the quake");
    }

    fn damage_row(st: &WorldState, a: &Address) -> Option<u8> {
        st.sites.get(site_a()).expect("site").wide.damage.get(&a.to_string()).map(|d| d.level)
    }

    /// Review pass 2: a home that falls is kept by its address too, so the loss of the next home does not
    /// lead back into the first ruin, which `ext.displaced` no longer names.
    #[test]
    fn a_second_lost_home_does_not_send_the_household_back_to_the_first() {
        let (mut st, or, both) = couple(61);
        let mut ruins = vec![shared_address(&st, both)];
        for home in [900, 950] {
            // the place graph names the home of the present address
            live_in(&mut st, &both, PlaceId(home));
            let ev = fall(&mut st, &or, &both, PlaceId(home));
            assert_eq!(ev.iter().filter(|e| matches!(e, SimEvent::Displaced { .. })).count(), 2, "{ev:?}");
            let next = shared_address(&st, both);
            assert!(!ruins.contains(&next), "home {home}: back in {next} of {ruins:?}");
            for a in &ruins {
                assert_eq!(damage_row(&st, a), Some(4), "home {home}: {a} is a ruin");
            }
            ruins.push(next);
        }
    }

    /// Review pass 2: the household fires of a midnight come before its local hazards. A quake that brings
    /// down the house that has just burnt hits the old address, not the one its people were given since.
    #[test]
    fn a_quake_after_a_household_fire_of_the_same_night_keeps_the_new_home() {
        let (mut st, or, both, burnt) = (61..90)
            .find_map(|seed| {
                let (mut st, or, both) = couple(seed);
                let (burnt, day, at) = (shared_address(&st, both), today(&st), st.now);
                crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
                both.iter().all(|p| st.people.get(*p).is_some_and(|p| p.core.alive)).then_some((st, or, both, burnt))
            })
            .expect("a couple that survives the fire");
        let new = shared_address(&st, both);
        assert_ne!(new, burnt);
        let ev = fall(&mut st, &or, &both, PlaceId(900));
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Displaced { .. })), "the home is lost once: {ev:?}");
        assert_eq!(shared_address(&st, both), new);
        for p in both {
            assert_eq!(st.people.get(p).and_then(|p| p.ext.displaced.as_ref()).map(|d| d.from), Some(burnt));
        }
        assert_eq!((damage_row(&st, &burnt), damage_row(&st, &new)), (Some(4), None));
    }

    /// Review pass 2: a home that was only fled may still stand: the flight is recorded, but the address is
    /// no ruin.
    #[test]
    fn a_home_that_was_only_fled_is_no_ruin() {
        let (mut st, or, both) = couple(61);
        let (day, at, home) = (today(&st), st.now, shared_address(&st, both));
        let displaced = hz::Displaced { day: day.0, cause: hz::HazardCause::Wildfire, home: Some(PlaceId(900)) };
        let ev = apply_world_effects(&mut st, &or, site_a(), day, at, &[WorldEffect::Fled { event: "wildfire_reach.test".into(), person: both[0], displaced: Some(displaced) }]);
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Displaced { who, .. } if *who == both[0])), "{ev:?}");
        assert_eq!(st.people.get(both[0]).and_then(|p| p.ext.displaced.as_ref()).map(|d| d.from), Some(home));
        assert_eq!(damage_row(&st, &home), None);
    }

    /// Review pass 2, through the whole hazard day: a quake on each of three days brings every house down,
    /// and the place graph is rebuilt in between. Nobody is ever rehoused in a ruin of the days before.
    #[test]
    fn a_household_never_returns_to_a_ruin_it_left() {
        let mut whole = 0;
        for seed in 61..69 {
            let (mut st, or, _) = calm_village(seed);
            let d0 = today(&st).0;
            let mut ruins: BTreeSet<Address> = BTreeSet::new();
            for k in 0..3 {
                // the rebuilt graph: a new home place for each address
                let mut homes: BTreeMap<Address, PlaceId> = BTreeMap::new();
                for pid in st.residents(site_a()) {
                    let a = st.people.get(pid).and_then(|p| p.ext.address).expect("address");
                    let new = PlaceId(1000 * (k + 1) + homes.len() as u64);
                    live_in(&mut st, &[pid], *homes.entry(a).or_insert(new));
                }
                ruins.extend(homes.into_keys());
                let day = LocalDay(d0 + k as i64);
                quake(&mut st, day);
                let at = end_of(&st, day);
                local_day(&mut st, &or, site_a(), day, at);
                for pid in st.residents(site_a()) {
                    let p = st.people.get(pid).expect("p");
                    let (left, now) = (&p.ext.displaced.as_ref().expect("displaced").from, p.ext.address.as_ref().expect("address"));
                    assert!(damage_row(&st, left).is_some_and(|l| l >= hz::DISPLACE_LEVEL), "seed {seed} day {k}: {left} is a ruin");
                    assert!(!ruins.contains(now), "seed {seed} day {k}: {pid:?} is back in {now}");
                }
            }
            whole += usize::from(!st.residents(site_a()).is_empty());
        }
        assert!(whole > 0, "somebody lives through all three quakes");
    }

    /// Review pass 3: the place graph is not rebuilt between the losses (a day shorter than the standard
    /// day), however far apart they are. A household fire takes every first home, a quake of the same
    /// day meets the people still in it, and each later quake meets them where they live by then: never
    /// in a ruin they left, and the next home is lost, recorded and replaced as the first one.
    #[test]
    fn the_next_home_is_lost_without_a_rebuilt_place_graph() {
        for (day_min, step) in [(1200, 1), (1440, 40)] {
            let mut whole = 0;
            for seed in 61..69 {
                let (mut st, or, _) = calm_village(seed);
                st.sites.get_mut(site_a()).expect("site").day_min = day_min;
                let place_of = |a: &Address| home_place_id(st.seed, site_a(), &a.to_string());
                let live: Vec<(PersonId, PlaceId)> = st.people.iter().filter_map(|(id, p)| p.ext.address.as_ref().map(|a| (id, place_of(a)))).collect();
                for (pid, home) in live {
                    live_in(&mut st, &[pid], home);
                }
                let d0 = today(&st).0;
                let mut ruins: BTreeSet<Address> = BTreeSet::new();
                for k in 0..3 {
                    let what = format!("{day_min} min, seed {seed}, loss {k}");
                    let day = LocalDay(d0 + k * step);
                    let at = end_of(&st, day);
                    let before: BTreeMap<PersonId, Address> = st.residents(site_a()).into_iter().map(|p| (p, st.people.get(p).and_then(|p| p.ext.address).expect("address"))).collect();
                    quake(&mut st, day);
                    let mut ev = Vec::new();
                    if k == 0 {
                        ev.extend(crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0));
                    }
                    ev.extend(local_day(&mut st, &or, site_a(), day, at));
                    ruins.extend(before.values().cloned());
                    let lost: BTreeSet<PlaceId> = ruins.iter().map(|a| home_place_id(st.seed, site_a(), &a.to_string())).collect();
                    for pid in st.residents(site_a()) {
                        let (p, old) = (st.people.get(pid).expect("p"), &before[&pid]);
                        let home = home_place_id(st.seed, site_a(), &old.to_string());
                        let d = p.ext.displaced.as_ref().expect("displaced");
                        assert_eq!(ev.iter().filter(|e| matches!(e, SimEvent::Displaced { who, .. } if *who == pid)).count(), 1, "{what}: {pid:?}");
                        assert_eq!((&d.from, d.home, p.ext.home), (old, Some(home), Some(home)), "{what}: {pid:?}");
                        assert!(st.sites.get(site_a()).expect("site").hazards.damage.contains_key(&home), "{what}: the quake met {old}");
                        assert!(damage_row(&st, old).is_some_and(|l| l >= hz::DISPLACE_LEVEL), "{what}: {old} is a ruin");
                        let new = p.ext.address.as_ref().expect("address");
                        assert!(!ruins.contains(new) && damage_row(&st, new).is_none(), "{what}: {pid:?} is in {new}");
                    }
                    let next = site_places(&st, None, site_a(), LocalDay(day.0 + 1));
                    assert!(next.iter().all(|p| !lost.contains(&p.id)), "{what}: a ruin is still somebody's home");
                }
                whole += usize::from(!st.residents(site_a()).is_empty());
            }
            assert!(whole > 0, "somebody lives through all three losses");
        }
    }

    /// Stormy hours on every day, but no month climate on odd standard days.
    struct OddDaysWithoutMonth;
    impl WeatherOracle for OddDaysWithoutMonth {
        fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
            Mild.at(lat, lon, at)
        }
        fn hazard_hours(&self, lat: f64, lon: f64, start: Instant, hours: u32) -> Option<Vec<HazardHour>> {
            Stormy.hazard_hours(lat, lon, start, hours)
        }
        fn month_climate(&self, lat: f64, lon: f64, at: Instant) -> Option<MonthClimate> {
            if at.minute().0.div_euclid(1440) % 2 != 0 {
                return None;
            }
            Stormy.month_climate(lat, lon, at)
        }
    }

    /// Review pass 1: a day without month climate is a gap and is not stepped, neither as a missed day
    /// (it used to take the month of the settled day) nor as the settled one.
    #[test]
    fn a_day_without_month_climate_is_a_gap() {
        let run = |wx: Arc<dyn WeatherOracle>| {
            let (mut st, mut or, _) = calm_village(6);
            or.weather = Some(wx);
            let mut d0 = today(&st).0;
            if clock_start(&st, LocalDay(d0)).minute().0.div_euclid(1440) % 2 != 0 {
                d0 += 1;
            }
            let mut settle = |d: i64| {
                let at = end_of(&st, LocalDay(d));
                local_day(&mut st, &or, site_a(), LocalDay(d), at)
            };
            settle(d0);
            let caught_up = settle(d0 + 2);
            let settled = settle(d0 + 3);
            let stepped = st.sites.get(site_a()).expect("site").hazards.events.iter().any(|e| e.day == d0 + 1);
            let gap = |ev: &[SimEvent], end: &str| ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards.no_month_climate:") && code.ends_with(end)));
            let missed = gap(&caught_up, &format!(":d{}", d0 + 1));
            assert!(!has_gap(&caught_up, "sim.hazards.no_hourly_weather") && !has_gap(&settled, "sim.hazards.no_hourly_weather"));
            (missed, stepped, gap(&settled, ""))
        };
        assert_eq!(run(Arc::new(Stormy)), (false, true, false), "every day has its month");
        assert_eq!(run(Arc::new(OddDaysWithoutMonth)), (true, false, true));
    }

    /// Puts a person in the street, away from home, busy and asleep until minute `until`.
    fn asleep_in_the_street(st: &mut WorldState, or: &WorldOracles, pid: PersonId, until: i64) {
        let street = we_contracts::effect::Location { place: PlaceId(80), pos: None };
        let at = st.now;
        apply_effects(st, or, &[Effect::Move { who: ActorId::Person(pid), to: street }], None, at).expect("move");
        let p = st.people.get_mut(pid).expect("p");
        (p.plan.busy_until, p.ext.woke) = (until, until);
    }

    /// The minutes at which the action and the sleep of a person end.
    fn plan_ends(st: &WorldState, pid: PersonId) -> (i64, i64) {
        let p = st.people.get(pid).expect("p");
        (p.plan.busy_until, p.ext.woke)
    }

    /// Review pass 3: a threat no stronger than the fear a person still has is no news to them: no
    /// second fear save, no event, no broken-off action. A stronger one frightens them more.
    #[test]
    fn a_weaker_threat_does_not_frighten_the_frightened_again() {
        let (mut st, or, ids) = calm_village(71);
        let at = st.now;
        let now = at.minute().0;
        let late = now + 600;
        for pid in &ids {
            asleep_in_the_street(&mut st, &or, *pid, late);
            st.people.get_mut(*pid).expect("p").mind.fear = we_mind::mind::morale::FearAnchor { m: now, v: 50.0 };
        }
        for k in 0..40 {
            for x in [10.0, 50.0] {
                let ev = frighten(&mut st, &or, at, &format!("k{k}"), ids.iter().map(|p| (*p, x)));
                assert!(ev.is_empty(), "threat {x}: {ev:?}");
            }
        }
        for pid in &ids {
            assert_eq!((fear_at(&st, &or, *pid, at), plan_ends(&st, *pid)), (50.0, (late, late)), "{pid:?}");
        }
        let ev = frighten(&mut st, &or, at, "stronger", ids.iter().map(|p| (*p, 60.0)));
        let changed = ev.iter().filter(|e| matches!(e, SimEvent::Mind(we_mind::events::MindEvent::FearChanged(_)))).count();
        assert_eq!(changed, ids.len(), "{ev:?}");
        for pid in &ids {
            let fear = fear_at(&st, &or, *pid, at);
            assert!(fear == 60.0 || fear == 90.0, "{pid:?}: {fear}");
        }
        assert_eq!(plan_ends(&st, ids[0]), (now, now), "who may flee now decides again");
    }

    /// Review pass 3: a panic settled for an instant the clock has already left never sends a person
    /// back in time: one that has faded by now breaks nothing off, one that has not ends the action now.
    #[test]
    fn a_panic_of_a_past_instant_breaks_off_at_the_clock() {
        use we_core::time::Span;
        let run = |ago_min: i64| {
            let (mut st, or, ids) = calm_village(72);
            let (me, now) = (ids[0], st.now.minute().0);
            asleep_in_the_street(&mut st, &or, me, now + 600);
            let at = st.now.saturating_add(Span::minutes(-ago_min));
            frighten(&mut st, &or, at, "test", [(me, 100.0)]);
            assert_eq!(fear_at(&st, &or, me, at), 100.0, "a panic at its own instant");
            let (busy, woke) = plan_ends(&st, me);
            (busy - now, woke - now)
        };
        assert_eq!(run(2 * 1440), (600, 600), "faded two days ago");
        assert_eq!(run(1), (0, 0), "still a panic a minute later");
    }

    /// Review pass 4: a site that was Statistical comes back into focus minutes after its local midnight,
    /// and the quake of the day it missed is settled in the next advance. The missed day comes before
    /// the turns of the NPCs, so a panic sends nobody back over hours they have lived already, and the
    /// result does not depend on the length of the advance (w1 6.1).
    #[test]
    fn a_panic_of_a_missed_day_repeats_no_hour_already_lived() {
        use we_core::sched::Lod;
        use we_core::time::Span;
        let run = |seed: u64, steps: &[i64]| {
            let (mut st, mut or, ids) = calm_village(seed);
            rebuild_graph(&mut st, &mut or);
            let day = today(&st);
            let back = end_of(&st, day).saturating_add(Span::minutes(2));
            st.set_site_lod(site_a(), Lod::Statistical).expect("lod");
            crate::daily::advance(&mut st, &or, &mut NoExecutor, back).expect("skip");
            quake(&mut st, day);
            st.set_site_lod(site_a(), Lod::Active).expect("lod");
            for pid in ids {
                let home = st.people.get(pid).and_then(|p| p.ext.home).expect("home");
                let to = we_contracts::effect::Location { place: home, pos: None };
                apply_effects(&mut st, &or, &[Effect::Move { who: ActorId::Person(pid), to }], None, back).expect("move");
            }
            let mut ev = Vec::new();
            for m in steps {
                ev.extend(crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, *m).expect("advance"));
            }
            (st, ev, back)
        };
        let mut fled = 0;
        for seed in 40..60 {
            let (long, ev, back) = run(seed, &[600]);
            let mut free: BTreeMap<ActorId, Instant> = BTreeMap::new();
            for e in &ev {
                if let SimEvent::Action { actor, verb, start, .. } = e {
                    assert!(*start >= back, "seed {seed}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}");
                }
                let SimEvent::Action { actor, verb, done: true, start, end, .. } = e else { continue };
                assert!(free.get(actor).is_none_or(|t| start >= t), "seed {seed}: {actor:?} starts {verb:?} at {start:?}, busy until {:?}", free.get(actor));
                free.insert(*actor, *end);
                fled += usize::from(verb.as_str() == crate::action::FLEE && *start == back);
            }
            let (short, _, _) = run(seed, &[10; 60]);
            assert_eq!(long.act.n, short.act.n, "seed {seed}: actions taken");
            assert_eq!(long.fingerprint().expect("fp"), short.fingerprint().expect("fp"), "seed {seed}");
        }
        assert!(fled > 0, "somebody still panics when the clock goes on");
    }

    /// Review pass 4: the place id domain is this crate's, so its `DOMAINS` lists it (the workspace
    /// uniqueness check reads only those lists), under the string stored place ids were derived from.
    #[test]
    fn the_place_id_domain_is_listed_by_its_owner() {
        assert_eq!(DOMAIN_PLACES.0, "world.places");
        assert_eq!(crate::DOMAINS.iter().filter(|d| d.0 == DOMAIN_PLACES.0).count(), 1);
    }

    /// Review pass 1: fear breaks off the action of the people the NPC loop decides for, never that of
    /// a player's person, and of nobody when fear has no role in the agency.
    #[test]
    fn fear_breaks_off_only_what_the_npc_loop_drives() {
        use crate::state::ControlKind;
        let run = |fear_role: bool| {
            let (mut st, mut or, ids) = calm_village(69);
            or.mind.agency.fear_role = fear_role;
            let (npc, player) = (ids[0], ids[2]);
            st.set_control(player, ControlKind::External(we_contracts::keys::ControllerId(1))).expect("control");
            let at = st.now;
            let late = at.minute().0 + 600;
            for pid in [npc, player] {
                asleep_in_the_street(&mut st, &or, pid, late);
            }
            frighten(&mut st, &or, at, "test", [(npc, 100.0), (player, 100.0)]);
            for pid in [npc, player] {
                assert!(fear_at(&st, &or, pid, at) >= or.mind.morale.flee_threshold);
                assert!(crate::action::flee_target(&st, &or, pid, at).is_some(), "{pid:?} has a home to run to");
            }
            // minutes from now to the end of the action and of the sleep
            let left = |pid: PersonId| {
                let (busy, woke) = plan_ends(&st, pid);
                (busy - at.minute().0, woke - at.minute().0)
            };
            (left(npc), left(player))
        };
        assert_eq!(run(true), ((0, 0), (600, 600)));
        assert_eq!(run(false), ((600, 600), (600, 600)));
    }

    /// Minutes of the timeline years the windows of `cataclysm_span` are cut at.
    const YEAR: i64 = MINUTES_PER_YEAR;

    fn minute(m: i64) -> Instant {
        Instant::at_minute(m)
    }

    /// A planet with next to no cataclysms but `forced`: all sea and no plates or volcanoes, the region
    /// "home" around site a and "away" two degrees to the north.
    fn schedule(st: &WorldState, forced: Vec<ForcedEventSpec>) -> Arc<CataclysmWorld> {
        let (lat, lon) = st.sites.get(site_a()).map(|s| (s.lat, s.lon)).expect("site");
        let mut planet = PlanetInput::earthlike(vec![Region::new("home", lat, lon, 1e6), Region::new("away", lat + 2.0, lon, 1e6)]);
        planet.ocean_fraction = 1.0;
        let impact = Some(PowerLaw { coeff: 1e-12, slope: 1.0 });
        let rates = RateInjection { impact, flare_factor: Some(0.0), volcano_factor: Some(0.0), pandemic_factor: Some(0.0), stellar: Some(Vec::new()) };
        let options = WorldOptions { rates, ..WorldOptions::default() };
        Arc::new(CataclysmWorld::with_options(3, planet, vec![], forced, options).expect("cataclysm world"))
    }

    /// A drought too mild to kill, from minute `start` for half a year; the harvest fails from a tenth of a
    /// year (52 596 min) after its start for one year.
    fn mild_drought(st: &WorldState, start: i64) -> ForcedEventSpec {
        ForcedEventSpec::new(Kind::Drought, years_of(&st.epoch, minute(start))).num("deficit", 0.1).num("duration_years", 0.5).num("radius_km", 500.0).text("region", "home")
    }

    fn plague(st: &WorldState, start: i64, region: &str, mortality: f64) -> ForcedEventSpec {
        ForcedEventSpec::new(Kind::Pandemic, years_of(&st.epoch, minute(start))).num("mortality", mortality).num("r0", 2.5).num("duration_years", 2.0).text("region", region)
    }

    /// The instants and details of the hazard rows of one kind.
    fn hazard_rows(ev: &[(Instant, SimEvent)], want: &str) -> Vec<(Instant, String)> {
        ev.iter().filter_map(|(t, e)| if let SimEvent::Hazard { kind, detail, .. } = e { (kind == want).then(|| (*t, detail.clone())) } else { None }).collect()
    }

    /// The price factor of the highest food level that acts in `[m0, m1]`.
    fn price_at(st: &WorldState, cw: &CataclysmWorld, m0: i64, m1: i64) -> f64 {
        let (lat, lon) = st.sites.get(site_a()).map(|s| (s.lat, s.lon)).expect("site");
        let acting = cw.acting(lat, lon, years_of(&st.epoch, minute(m0)), years_of(&st.epoch, minute(m1)), Detail::Near, None).expect("acting");
        cataclysm_grain_factor(acting.iter().filter(|a| is_food_channel(a.channel)).map(|a| a.level).fold(0.0, f64::max))
    }

    /// goldens:G6: a node inside the window is reported once, at its own instant, over adjacent windows
    /// and the days after them; the price factor is that of the end of each window and ends with the node.
    #[test]
    fn a_node_of_a_year_is_reported_once_and_its_price_ends() {
        let mut or = oracles(false);
        let (mut st, _) = world(80, &or);
        let start = YEAR + 432_000;
        let cw = schedule(&st, vec![mild_drought(&st, start)]);
        or.cataclysm = Some(cw.clone());
        let price = |st: &WorldState| st.sites.get(site_a()).expect("site").cataclysm_price;
        let seen = |st: &WorldState| st.sites.get(site_a()).expect("site").cataclysm_seen.len();

        let ev = cataclysm_span(&mut st, &or, site_a(), minute(YEAR), minute(2 * YEAR));
        let want = [(minute(start), "f0:drought/drought:drought:drought".to_string()), (minute(start + 52_596), "f0:drought/crop_failure:cropfailure:cropfailure".to_string())];
        assert_eq!(hazard_rows(&ev, "cataclysm"), want);
        assert_eq!(hazard_rows(&ev, "cataclysm_price").iter().map(|(t, _)| *t).collect::<Vec<_>>(), [minute(2 * YEAR)]);
        assert_eq!((price(&st), seen(&st)), (price_at(&st, &cw, 2 * YEAR, 2 * YEAR), 2));
        assert!(price(&st) > 1.0);

        // the drought is over and the harvest recovers: the end of the window, not its worst day
        let late = 1_400_000;
        let ev = cataclysm_span(&mut st, &or, site_a(), minute(2 * YEAR), minute(late));
        assert!(hazard_rows(&ev, "cataclysm").is_empty(), "both nodes were reported in the year before: {ev:?}");
        assert_eq!((price(&st), seen(&st)), (price_at(&st, &cw, late, late), 1));
        assert!(price(&st) > 1.0 && price(&st) < price_at(&st, &cw, 2 * YEAR, late));

        // back in detail: a day in which the crop failure goes on does not report it either
        let next = minute(late + 1440);
        let day = today(&st);
        let ev = cataclysm_day(&mut st, &or, site_a(), day, next);
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Hazard { kind, .. } if kind == "cataclysm")), "{ev:?}");

        let ev = cataclysm_span(&mut st, &or, site_a(), next, minute(3 * YEAR));
        assert!(hazard_rows(&ev, "cataclysm").is_empty(), "{ev:?}");
        assert_eq!(hazard_rows(&ev, "cataclysm_price_ended"), [(minute(3 * YEAR), "grain".to_string())]);
        assert_eq!((price(&st), seen(&st)), (1.0, 0));
        assert!(cataclysm_span(&mut st, &or, site_a(), minute(3 * YEAR), minute(4 * YEAR)).is_empty());
    }

    /// A node that acted before the window is stamped with the start of it, one from elsewhere with its
    /// arrival at the site, not with its start at the source.
    #[test]
    fn a_node_of_a_year_is_stamped_with_its_arrival() {
        let mut or = oracles(false);
        let (mut st, _) = world(81, &or);
        let start = YEAR + 1000;
        or.cataclysm = Some(schedule(&st, vec![mild_drought(&st, start)]));
        let from = minute(start + 10_000);
        let ev = cataclysm_span(&mut st, &or, site_a(), from, minute(2 * YEAR));
        assert_eq!(hazard_rows(&ev, "cataclysm").iter().map(|(t, _)| *t).collect::<Vec<_>>(), [from, minute(start + 52_596)]);

        // a harmless and a deadly epidemic, each spreading from the region in the north
        for mortality in [0.0, 0.3] {
            let (mut st, _) = world(81, &or);
            let cw = schedule(&st, vec![plague(&st, start, "away", mortality)]);
            or.cataclysm = Some(cw.clone());
            let (lat, lon) = st.sites.get(site_a()).map(|s| (s.lat, s.lon)).expect("site");
            let ev = cataclysm_span(&mut st, &or, site_a(), minute(YEAR), minute(3 * YEAR));
            let rows = hazard_rows(&ev, "cataclysm");
            let (t, _) = rows.iter().find(|(_, d)| d.starts_with("f0:pandemic/pandemic:")).expect("the epidemic arrives");
            let here = |t: Instant| {
                let y = years_of(&st.epoch, t);
                cw.acting(lat, lon, y, y, Detail::Near, None).expect("acting").iter().any(|a| a.node == "F0:pandemic/pandemic")
            };
            assert!(*t > minute(start + 1440), "mortality {mortality}: it takes time to come: {t:?}");
            assert!(!here(t.saturating_add(Span::minutes(-1))) && here(t.saturating_add(Span::minutes(1))), "mortality {mortality}: {t:?}");
        }
    }

    /// goldens:G6: a window over a year boundary is the two windows cut there: same rows in ascending
    /// order, same dead, same state.
    #[test]
    fn a_span_cut_at_a_year_boundary_is_the_same() {
        let mut died = 0;
        for seed in 80..90 {
            let run = |cuts: &[i64]| {
                let mut or = oracles(false);
                let (mut st, _) = world(seed, &or);
                or.cataclysm = Some(schedule(&st, vec![mild_drought(&st, 2 * YEAR - 60_000), plague(&st, YEAR + 300_000, "home", 0.5)]));
                let ev: Vec<(Instant, SimEvent)> = cuts.windows(2).flat_map(|w| cataclysm_span(&mut st, &or, site_a(), minute(w[0]), minute(w[1]))).collect();
                (ev, st.fingerprint().expect("fp"))
            };
            let whole = run(&[YEAR + 5000, 3 * YEAR + 70]);
            assert_eq!(whole, run(&[YEAR + 5000, 2 * YEAR, 3 * YEAR, 3 * YEAR + 70]), "seed {seed}");
            assert!(whole.0.windows(2).all(|w| w[0].0 <= w[1].0), "seed {seed}: {:?}", whole.0);
            died += whole.0.iter().filter(|(_, e)| matches!(e, SimEvent::PersonDied { .. })).count();
        }
        assert!(died > 0, "the epidemic kills somebody");
    }

    /// goldens:G6: the deaths of a window are keyed draws against 1 - exp(-H): the same state has the same
    /// dead, whoever else lives there; the share is that of the hazard; nobody is frightened, and who
    /// dies of age in the window is left to `settle_deaths`.
    #[test]
    fn the_dead_of_a_year_are_keyed() {
        let (from, to) = (minute(YEAR), minute(2 * YEAR));
        // the residents of site a and whether each lives, without `gone` from the start, and the p of the year
        let run = |seed: u64, gone: Option<usize>| -> (Vec<bool>, f64) {
            let mut or = oracles(false);
            let (mut st, ids) = world(seed, &or);
            let here: Vec<PersonId> = ids.into_iter().filter(|p| st.people.get(*p).is_some_and(|p| p.core.site == site_a())).collect();
            for pid in &here {
                let p = st.people.get_mut(*pid).expect("p");
                (p.ext.home, p.core.dies) = (None, minute(100 * YEAR));
            }
            // the last one dies of age in the window
            st.people.get_mut(*here.last().expect("resident")).expect("p").core.dies = minute(YEAR + 1000);
            if let Some(i) = gone {
                apply_deaths(&mut st, &[(here[i], "test".to_string())], from);
            }
            let cw = schedule(&st, vec![plague(&st, YEAR - 1000, "home", 0.5)]);
            or.cataclysm = Some(cw.clone());
            let ev = cataclysm_span(&mut st, &or, site_a(), from, to);
            assert!(!ev.iter().any(|(_, e)| matches!(e, SimEvent::Mind(_))), "seed {seed}: fear of a past event: {ev:?}");
            for (t, e) in &ev {
                if let SimEvent::PersonDied { at, cause, .. } = e {
                    assert!(*t == to && *at == to && cause.starts_with("cataclysm:"), "seed {seed}: {e:?}");
                }
            }
            let (lat, lon) = st.sites.get(site_a()).map(|s| (s.lat, s.lon)).expect("site");
            let h: f64 = cw.exposure(lat, lon, years_of(&st.epoch, from), years_of(&st.epoch, to), None, &Shelter::default()).expect("exposure").iter().map(|x| x.integrated_hazard).sum();
            (here.iter().map(|p| st.people.get(*p).expect("p").core.alive).collect(), p_death(h, 1.0))
        };
        let (mut dead, mut all, mut p) = (0usize, 0usize, 0.0);
        for seed in 80..110 {
            let (alive, p_year) = run(seed, None);
            p = p_year;
            assert_eq!(alive, run(seed, None).0, "seed {seed}: the same state has the same dead");
            assert!(alive.last().is_some_and(|a| *a), "seed {seed}: the lifespan settles this one");
            assert_eq!(alive[1..], run(seed, Some(0)).0[1..], "seed {seed}: the draw of one does not hang on another");
            let drawn = &alive[..alive.len() - 1];
            dead += drawn.iter().filter(|a| !**a).count();
            all += drawn.len();
        }
        let share = dead as f64 / all as f64;
        assert!(p > 0.1 && p < 0.9 && (share - p).abs() < 0.2, "{dead} of {all} dead, p {p}");
    }

    /// life:WB-12: the folded days of an off-screen site run in order like the days on screen. A day that is
    /// settled again, or one the ledger is already past, steps nothing twice and harms nobody; the next
    /// day goes on from the ledger.
    #[test]
    fn a_day_settled_again_changes_nothing() {
        let (mut st, mut or, _) = calm_village(6);
        or.weather = Some(Arc::new(Stormy));
        let d0 = today(&st).0;
        let settle = |st: &mut WorldState, k: i64| {
            let day = LocalDay(d0 + k);
            let at = end_of(st, day);
            local_day(st, &or, site_a(), day, at)
        };
        let cursor = |st: &WorldState| st.sites.get(site_a()).expect("site").hazards.state.day;
        for k in 0..5 {
            assert!(!settle(&mut st, k).is_empty(), "day {k} is stormy");
            assert_eq!(cursor(&st), Some(d0 + k));
        }
        let before = st.fingerprint().expect("fp");
        for k in [4, 1, 3] {
            let ev = settle(&mut st, k);
            assert!(ev.is_empty(), "day {k} again: {ev:?}");
        }
        assert_eq!(st.fingerprint().expect("fp"), before);
        settle(&mut st, 5);
        let days: Vec<i64> = st.sites.get(site_a()).expect("site").hazards.events.iter().map(|e| e.day).collect();
        assert_eq!(cursor(&st), Some(d0 + 5));
        assert!(days.contains(&(d0 + 5)) && days.windows(2).all(|w| w[0] <= w[1]), "each day is stepped once, in order: {days:?}");
    }

    const HOUSE: PlaceId = PlaceId(301);
    const FIELD: PlaceId = PlaceId(304);

    /// Site A at the tier `lod`: a house where its people live and a field where all of them stand.
    fn in_the_field(lod: Lod) -> (WorldState, WorldOracles, Vec<PersonId>) {
        let places = vec![spot(HOUSE, PlaceKind::Hall, Light::Indoor), spot(FIELD, PlaceKind::Field, Light::Outdoor)];
        let graph = PlaceGraph { seed: we_core::id::WorldSeed(1), settlement: site_a(), places, links: Vec::new(), doors: Vec::new(), home: None, work: None };
        let mut or = WorldOracles::bare();
        or.weather = Some(Arc::new(Calm));
        or.roads = Some(Arc::new(GraphRoads { graphs: [(site_a(), graph)].into_iter().collect(), opts: Default::default() }));
        let (mut st, _) = world(71, &or);
        let ids = st.residents(site_a());
        for pid in &ids {
            st.people.get_mut(*pid).expect("p").ext.home = Some(HOUSE);
            st.whereabouts.place(ActorId::Person(*pid), FIELD, None, None).expect("placed");
        }
        st.set_site_lod(site_a(), lod).expect("lod");
        (st, or, ids)
    }

    /// Who of the people in the field is hurt by a storm that fells a tree on everybody in the open, some
    /// days after the start. The day is run while the clock stands `past` minutes after its end.
    fn hurt_by_a_storm(lod: Lod, past: i64) -> Vec<bool> {
        let (mut st, or, ids) = in_the_field(lod);
        let (now, epoch) = (st.now, st.epoch);
        let clock = st.sites.get(site_a()).expect("site").clock(epoch);
        let d = clock.local(now).day.0 + 3;
        fell_trees(&mut st, d);
        let at = clock.day_start(LocalDay(d + 1));
        st.now = at.saturating_add(Span::minutes(past));
        let ev = local_day(&mut st, &or, site_a(), LocalDay(d), at);
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards"))), "{ev:?}");
        ids.iter().map(|pid| is_hurt(&st, *pid)).collect()
    }

    /// Puts a storm that fells a tree on everybody in the open on local day `d`, the first day not stepped yet.
    fn fell_trees(st: &mut WorldState, d: i64) {
        let s = st.sites.get_mut(site_a()).expect("site");
        s.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
        s.hazards.state.day.get_or_insert(d - 1);
        let data = hz::HazardKind::Storm { gust_ms: 20.0, level: 0, trees: 1.0, cover: 1.0 };
        s.hazards.events.push(hz::HazardEvent { id: format!("only.x{d}"), day: d, minute: 600, dur_min: 60, near: true, start: d * i64::from(s.day_min) + 600, data });
    }

    fn is_hurt(st: &WorldState, pid: PersonId) -> bool {
        let p = st.person(pid).expect("p");
        !p.core.alive || !p.body.as_ref().expect("body").wounds.is_empty()
    }

    /// stubs:S12: nobody acts in the days a long advance folds, though the site is Active and the days end
    /// ahead of the clock: a storm on each of them spares who stood in the field when it began.
    #[test]
    fn s12_the_people_of_folded_days_are_at_home() {
        let (mut st, mut or, ids) = in_the_field(Lod::Active);
        or.cfg.max_catchup_days = 5;
        let first = today(&st).0;
        for d in first..first + 30 {
            fell_trees(&mut st, d);
        }
        let until = st.now.saturating_add(Span::minutes(20 * 1440));
        crate::daily::fold_timed(&mut st, &or, until);
        assert!(today(&st).0 > first + 5, "the days were folded");
        let met = &st.sites.get(site_a()).expect("site").hazards.applied;
        for pid in ids {
            assert!(met.values().any(|who| who.contains(&pid)), "the storms came: {met:?}");
            assert!(!is_hurt(&st, pid), "a tree fell on {pid:?}");
        }
    }

    /// DECISIONS 63: a dwelling its people left before the day is no place any more, nor are its rooms, though
    /// the graph still has it. Who is registered there lives in the next home by then; anybody else who
    /// stands there is in the open.
    #[test]
    fn s12_a_ruin_left_before_the_day_is_no_place() {
        let (mut st, or, ids) = in_the_field(Lod::Active);
        let day = today(&st);
        let old = Address { street: 1, house: 1, flat: None };
        let new = Address { street: 1, house: 2, flat: None };
        let next = home_place_id(st.seed, site_a(), &new.to_string());
        let lose = |st: &mut WorldState, on: LocalDay| {
            for pid in &ids {
                let x = &mut st.people.get_mut(*pid).expect("p").ext;
                x.address = Some(new);
                x.displaced = Some(crate::wide::Displaced { day: on, cause: "quake".to_string(), from: old, home: Some(HOUSE) });
            }
        };
        let ids_of = |st: &WorldState| -> Vec<PlaceId> { site_places(st, or.place_graph(site_a()), site_a(), day).iter().map(|p| p.id).collect() };
        // lost at the end of the day itself: it was still their home
        lose(&mut st, day);
        assert_eq!(ids_of(&st), [HOUSE, FIELD]);
        lose(&mut st, LocalDay(day.0 - 1));
        let mut want = vec![FIELD, next];
        want.sort();
        assert_eq!(ids_of(&st), want);
        live_in(&mut st, &ids[..2], HOUSE);
        // the second one never lived in the ruin he stands in
        st.people.get_mut(ids[1]).expect("p").ext.home = Some(next);
        let graph = or.place_graph(site_a());
        let places = site_places(&st, graph, site_a(), day);
        let now = Some(st.now);
        assert!(matches!(stand_of(&st, graph, &places, ids[0], day, now), Stand::In(p) if p.id == next && p.indoor));
        assert!(matches!(stand_of(&st, graph, &places, ids[1], day, now), Stand::Road));
        assert!(matches!(stand_of(&st, graph, &places, ids[2], day, now), Stand::In(p) if p.id == FIELD && !p.indoor));
    }

    /// DECISIONS 65: the place graph is rebuilt in the middle of a local day, and the day is judged by the new
    /// one. Who was in his registered home before the rebuild, and has another one in the new graph, is under the
    /// roof of that one all day: he lost the old home, or two since the last graph, or only got a new address.
    /// Nobody walked, so his trail has no movement. A guest in a dwelling the new graph lacks is in no known place.
    #[test]
    fn a_new_home_in_a_rebuilt_graph_is_no_movement() {
        let (mut st, or, ids) = in_the_field(Lod::Active);
        let day = LocalDay(today(&st).0 + 1);
        let (from, to) = (clock_start(&st, day), end_of(&st, day));
        let (old, between) = (PlaceId(900), PlaceId(901));
        let from_address = Address { street: 1, house: 1, flat: None };
        let lost = |home: PlaceId| Some(crate::wide::Displaced { day: LocalDay(day.0 - 1), cause: "quake".to_string(), from: from_address, home: Some(home) });
        // The home `ext.home` names and the last loss: lost, moved without a loss, lost twice, and a guest.
        let cases = [(old, lost(old)), (old, None), (between, lost(between)), (HOUSE, None)];
        let graph = or.place_graph(site_a());
        for (pid, (named, displaced)) in ids.iter().zip(cases) {
            let registered = if named == HOUSE { HOUSE } else { old };
            let ext = &mut st.people.get_mut(*pid).expect("p").ext;
            (ext.home, ext.displaced) = (Some(named), displaced);
            st.whereabouts.relocate(ActorId::Person(*pid), old, None, from);
            // The graph in use is the new one: it has HOUSE and neither of the others.
            register_home(&mut st, *pid, Some(registered), Some(HOUSE), |h| graph.is_some_and(|g| g.place(h).is_ok()));
            assert_eq!(st.people.get(*pid).expect("p").ext.home, Some(HOUSE));
        }
        let places = site_places(&st, graph, site_a(), day);
        let morning = Some(from.saturating_add(Span::minutes(42)));
        for pid in &ids[..3] {
            assert!(matches!(stand_of(&st, graph, &places, *pid, day, morning), Stand::In(p) if p.id == HOUSE && p.indoor), "{pid:?}");
            assert_eq!(shelter_over(&st, graph, &places, *pid, day, Some((from, to))), (HOME_SHELTER, false), "{pid:?}");
            assert_eq!(st.whereabouts.place_of(ActorId::Person(*pid)), Some(HOUSE), "{pid:?}");
            assert!(st.whereabouts.moves_between(ActorId::Person(*pid), from, to).is_empty(), "{pid:?}");
        }
        assert!(matches!(stand_of(&st, graph, &places, ids[3], day, morning), Stand::Unknown));
    }

    /// DECISIONS 65, through the whole hazard day: a fire elsewhere at midnight gives the widow of a dead head an
    /// address of her own, though she lost nothing, and the place graph is rebuilt inside the next day. A storm
    /// before the rebuild meets her at home: no gap, and no tree falls on her.
    #[test]
    fn who_moves_without_a_loss_is_at_home_before_the_rebuild_too() {
        let mut cases = 0;
        for seed in 61..100 {
            let (mut st, mut or, [head, widow]) = couple(seed);
            rebuild_graph(&mut st, &mut or);
            let (day, now, old) = (today(&st), st.now, shared_address(&st, [head, widow]));
            let midnight = end_of(&st, day);
            apply_deaths(&mut st, &[(head, "test".to_string())], now);
            crate::wide::house_fires(&mut st, &or, site_a(), day, midnight, 0.5);
            let moved = st.people.get(widow).is_some_and(|p| p.core.alive && p.ext.displaced.is_none() && p.ext.address.as_ref() != Some(&old));
            if !moved {
                continue;
            }
            cases += 1;
            let next = LocalDay(day.0 + 1);
            let end = end_of(&st, next);
            fell_trees(&mut st, next.0);
            // The storm begins at minute 600 of the day, the graph is rebuilt an hour later.
            st.now = midnight.saturating_add(Span::minutes(660));
            assert!(st.now < end, "the rebuild is inside the day");
            rebuild_graph(&mut st, &mut or);
            let left = home_place_id(st.seed, site_a(), &old.to_string());
            assert!(or.place_graph(site_a()).is_some_and(|g| g.place(left).is_err()), "seed {seed}: nobody lives at {old} now");
            let ev = local_day_as(&mut st, &or, site_a(), next, end, true);
            assert!(!has_gap(&ev, NO_PLACE_GAP), "seed {seed}: {ev:?}");
            let met = &st.sites.get(site_a()).expect("site").hazards.applied;
            for pid in st.residents(site_a()) {
                assert!(met.values().any(|who| who.contains(&pid)), "seed {seed}: the storm came: {met:?}");
                assert!(!is_hurt(&st, pid), "seed {seed}: a tree fell on {pid:?}");
            }
        }
        assert!(cases > 0, "a fire elsewhere moves a widow who lost nothing");
    }

    /// space-place-graph#0: the exposure of a cataclysm is an integral over the day, so a roof shelters for the
    /// hours somebody was under it. Between two sites there is none; on a day nobody lived all are at home.
    #[test]
    fn a_cataclysm_shelters_for_the_hours_under_a_roof() {
        let (mut st, or, ids) = in_the_field(Lod::Active);
        let day = LocalDay(today(&st).0 + 1);
        let (from, to) = (clock_start(&st, day), end_of(&st, day));
        let quarter = from.saturating_add(Span::ms(to.since(from).as_ms() / 4));
        // The first goes home after a quarter of the day, the second leaves for another site then.
        st.whereabouts.relocate(ActorId::Person(ids[0]), HOUSE, None, quarter);
        st.whereabouts.depart(ActorId::Person(ids[1]), quarter).expect("he stood in the field");
        let graph = or.place_graph(site_a());
        let places = site_places(&st, graph, site_a(), day);
        let shelter = |pid: PersonId, window: Option<(Instant, Instant)>| shelter_over(&st, graph, &places, pid, day, window);
        let (part, unknown) = shelter(ids[0], Some((from, to)));
        assert!((part - (0.25 + 0.75 * HOME_SHELTER)).abs() < 1e-9 && !unknown, "{part}");
        assert_eq!(shelter(ids[0], Some((quarter, to))), (HOME_SHELTER, false));
        assert_eq!(shelter(ids[1], Some((from, to))), (1.0, false));
        assert_eq!(shelter(ids[2], Some((from, to))), (1.0, false));
        assert_eq!(shelter(ids[2], None), (HOME_SHELTER, false));
    }

    /// The clock of a slice that steps through the end of the day.
    const LIVED: i64 = -600;

    /// stubs:S12: who stood in the field when his site left the focus is at home on the days nobody steps
    /// him: a storm some days later hurts nobody there.
    #[test]
    fn s12_people_of_a_site_out_of_focus_are_at_home() {
        assert_eq!(hurt_by_a_storm(Lod::Active, LIVED), [true; 5], "stepped people are where they stand");
        assert_eq!(hurt_by_a_storm(Lod::Background, LIVED), [false; 5], "the others are at home");
    }

    /// stubs:S12: a day the clock passed before it was run (a site back from the Statistical tier) was lived by
    /// nobody: the place where people stand now, at an Active site, is not where its storm met them.
    #[test]
    fn s12_a_day_caught_up_later_finds_people_at_home() {
        for past in [0, 1, 300 * 1440] {
            assert_eq!(hurt_by_a_storm(Lod::Active, past), [false; 5], "{past} minutes after the day");
        }
    }

    /// Off the focus a scene still knows where its people are, and who has no home is in no known place.
    #[test]
    fn s12_who_is_not_stepped_stands_at_home_unless_a_scene_holds_him() {
        let (mut st, or, ids) = in_the_field(Lod::Background);
        st.people.get_mut(ids[1]).expect("held").scene_held = Some(we_core::id::SceneId(1));
        st.people.get_mut(ids[2]).expect("homeless").ext.home = None;
        let stands = |st: &WorldState, at: Instant| -> Vec<Option<PlaceId>> {
            let (graph, day) = (or.place_graph(site_a()), today(st));
            let places = site_places(st, graph, site_a(), day);
            ids[..3].iter().map(|pid| match stand_of(st, graph, &places, *pid, day, was_lived(st, site_a(), at).then_some(at)) {
                Stand::In(p) => Some(p.id),
                Stand::Road | Stand::Away | Stand::Unknown => None,
            }).collect()
        };
        let ahead = st.now.saturating_add(Span::minutes(1));
        assert_eq!(stands(&st, ahead), [Some(HOUSE), Some(FIELD), None]);
        st.set_site_lod(site_a(), Lod::Active).expect("lod");
        assert_eq!(stands(&st, ahead), [Some(FIELD); 3]);
        assert_eq!(stands(&st, st.now), [Some(HOUSE), Some(FIELD), None], "a day caught up");
    }
}

#[cfg(test)]
mod rumour_tests {
    use super::*;
    use crate::tests::{oracles, site_a, world};
    use we_core::time::Span;

    /// Texts of the rumour gaps among the returned events.
    fn rumour_gaps(ev: &[SimEvent]) -> Vec<&str> {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::Gap { code } if code.starts_with("sim.wide.rumor:") => Some(code.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Exactly one rumour gap, and it names `who`.
    fn assert_only_gap_is_of(ev: &[SimEvent], who: PersonId) {
        let gaps = rumour_gaps(ev);
        assert_eq!(gaps.len(), 1, "{ev:?}");
        assert!(gaps[0].starts_with(&format!("sim.wide.rumor:{who:?}:")), "{gaps:?}");
    }

    /// The stepper's rumour effect passes on the gap of a resident whose ledger refuses the fact.
    #[test]
    fn a_hazard_rumour_a_resident_cannot_learn_reaches_the_events() {
        let or = oracles(false);
        let fx = [WorldEffect::Rumour { event: "x".into(), cause: hz::HazardCause::Flood, strength: None }];
        let (mut st, ids) = world(45, &or);
        let (day, at) = (LocalDay(3), st.now.saturating_add(Span::minutes(1)));
        st.knowledge.suspend(ActorId::Person(ids[0]), st.now).expect("suspend");
        let ev = apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
        assert_only_gap_is_of(&ev, ids[0]);
        // With every ledger open the same effect leaves no gap.
        let (mut st, _) = world(45, &or);
        let ev = apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
        assert!(rumour_gaps(&ev).is_empty(), "{ev:?}");
    }

    /// The same for the rumour of a house fire (`wide::house_fires`), for a resident who survives it.
    #[test]
    fn a_house_fire_rumour_a_survivor_cannot_learn_reaches_the_events() {
        let or = oracles(false);
        let (mut st, _) = world(43, &or);
        let (day, at) = (LocalDay(3), st.now.saturating_add(Span::minutes(1)));
        let ev = crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
        assert!(rumour_gaps(&ev).is_empty(), "{ev:?}");
        // The rolls are keyed, so whoever lived through the fire lives through it again.
        let who = st.residents(site_a()).first().copied().expect("a survivor");
        let (mut st, _) = world(43, &or);
        st.knowledge.suspend(ActorId::Person(who), st.now).expect("suspend");
        let ev = crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
        assert_only_gap_is_of(&ev, who);
    }
}
