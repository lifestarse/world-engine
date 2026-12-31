//! Local hazards of a settlement (w1 3.28, s10 2.1-2.6, 6.1). The hazards of a local day are drawn into the ledger of the
//! site when the day begins (`draw_day`): those of its own ground and sky, the strikes of the planet schedule that
//! reach it, and the fires of its homes. Each strikes once, at its own minute (`strike_due`), and every
//! `WorldEffect` goes through the world's single writers (wounds via `apply_effects`, deaths via `life`, homes via
//! `homes`, damage, repair and news via `wide`). Site facts come from the planet, hourly weather from the
//! [`WeatherOracle`](crate::oracles::WeatherOracle), places from the place graph of the site
//! (`WorldOracles::place_graph`); people stand where the whereabouts registry had them at the minute of an event, and at home
//! on days nobody steps them (`stand_of`, DECISIONS 63, 65). Missing planet, weather or place data is a gap, never a
//! substituted site or sky. The nodes of the planet schedule that strike nothing (famine, sickness, radiation) are
//! settled by the day or by the window (`cataclysm_day`, `cataclysm_span`).
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::life::{apply_deaths, apply_deaths_at};
use crate::oracles::{hours_between, WeatherOracle, WorldOracles};
use crate::state::{House, NodeLoss, Person, WorldState};
use crate::wide::{self, News, Reach};
use std::collections::{BTreeMap, BTreeSet};
use we_body::types::IllnessId;
use we_checks::saves::SaveEffect;
use we_checks::{DiceScope, DiceSource, RollKey};
use we_contracts::effect::{Effect, Party};
use we_contracts::genesis::TechTier;
use we_contracts::keys::GoodId;
use we_contracts::lump::Sink;
use we_contracts::scales::{FearState, ItemKind, ItemState};
use we_contracts::space::{Address, Place, PlaceGraph};
use we_core::id::{derive_id, ActorId, ItemId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::rng::{Domain, Stream};
use we_core::sched::Lod;
use we_core::time::{
    DayClock, Epoch, Instant, LocalDay, Span, JULIAN_YEAR_SECONDS, MINUTES_PER_YEAR,
};
use we_environ::dwelling::{roof_material, wall_material, DwellingClimate, HousingClass};
use we_hazards::cataclysm::{
    years_of, ActiveNode, CataclysmWorld, Detail, Exposure, HazardChannel, Kind, NodeKind,
    QueryError, QuerySite, Shelter, Sign,
};
use we_hazards::local::{
    self as hz, BuildingClass, DayHours, MonthClimate, PersonInfo, PlaceInfo, WorldDay, WorldEffect,
};
use we_hazards::physics::volcano::RoofClass;
use we_space::whereabouts::Spot;

/// Settled people per km2: the plot area per resident that sizes the disc of the stepper
/// (`sim_footprint_km`) \[NEW\] \[unverified\].
pub const SETTLED_PER_KM2: f64 = 3000.0;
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
    let climate = DwellingClimate {
        t_mean_c: Some(hsite.t_mean_c),
        t_cold_c: Some(hsite.t_cold_c),
        precip_mm: Some(hsite.precip_mm),
        biome: Some(hsite.biome),
        slope_deg: Some(hsite.slope_deg),
    }
    .nums();
    let class = if flat {
        HousingClass::Flat
    } else {
        HousingClass::House
    };
    (
        BuildingClass::of_wall(wall_material(class, tech, &climate)),
        hz::roof_class_of(roof_material(class, tech, &climate)),
    )
}

/// RNG domain of derived place ids, listed in this crate's `det::DOMAINS`; the place graph of we-world
/// (`places`) derives its ids from it too. The prefix is historical: the place graph owned the domain
/// first, and the string is part of the save format (every stored place id comes from it).
pub const DOMAIN_PLACES: Domain = Domain("world.places");

/// \[NEW\] Stable id of the place `key` of a site: the one derivation of place ids, for the place graph
/// of we-world and for the hazard pass.
pub fn place_id(seed: WorldSeed, site: SiteId, key: &str) -> PlaceId {
    derive_id(
        Stream::root(seed).domain(DOMAIN_PLACES),
        (u64::from(site.cell.0), u64::from(site.nth), key),
    )
}

/// \[NEW\] The id the place graph gives the dwelling with the key `dwelling` (`dwelling_key`) of a site.
pub fn home_place_id(seed: WorldSeed, site: SiteId, dwelling: &str) -> PlaceId {
    place_id(seed, site, &format!("home.{dwelling}"))
}

/// \[NEW\] The address key under which the place graph houses a person: their address (`Display` form),
/// or a key of their own while they have none. The one source of this rule for the hazard pass
/// (`home_on`) and for the place graph of we-world (`places::site_graph`).
pub fn dwelling_key(p: &Person) -> String {
    p.ext
        .address
        .as_ref()
        .map_or_else(|| format!("p{}", p.core.natural), |a| a.to_string())
}

/// \[NEW\] The address of the home place `home` a person loses. That is their present address only while
/// `ext.home` still is the place of it: it may lag behind the address after two losses, or when he moved in with
/// somebody by an act, and names the old dwelling until the place graph is rebuilt. The graph
/// in use has the address of that dwelling. A place the graph has no address for (a world without
/// graphs, the own key of a person who had no address) counts as the present address.
fn address_of_home(
    or: &WorldOracles,
    seed: WorldSeed,
    p: &Person,
    home: Option<PlaceId>,
) -> Option<Address> {
    let moved_from = home
        .filter(|h| *h != home_place_id(seed, p.core.site, &dwelling_key(p)))
        .and_then(|h| or.roads.as_ref()?.address_of(p.core.site, h));
    moved_from.or(p.ext.address)
}

/// \[NEW\] The home place of a person at the instant `by`, the one a hazard of that instant meets.
/// `ext.home` names a lost home (`Displaced.home`) until we-world rebuilds the place graph at the next
/// standard midnight. Whoever lost it at `by` or before lives at his present address by then, in the place the
/// rebuilt graph will have for it: the aftershock of the afternoon finds him there and not in the ruin of the
/// morning. None = the person has no home place: they never had one, or came from another site
/// (`Handler::Travel`) since the graph was last rebuilt.
pub(crate) fn home_on(seed: WorldSeed, p: &Person, by: Instant) -> Option<PlaceId> {
    let home = p.ext.home?;
    if !p
        .ext
        .displaced
        .as_ref()
        .is_some_and(|d| d.home == Some(home) && d.at <= by)
    {
        return Some(home);
    }
    Some(home_place_id(seed, p.core.site, &dwelling_key(p)))
}

/// \[NEW\] Gives a person the home `home` that a rebuilt place graph has for him (we-world `refresh_places`).
/// That is a new entry in the register and not a movement (DECISIONS 65): when the graph no longer has the home
/// he was registered in, his row and his trail name the new one in its place, also for the hours before the
/// rebuild, which are judged later and by the new graph. It does not matter why he has another home: he lost the
/// old one, or he moved in with somebody. `registered` is his home in the graph used until now; it differs from
/// `ext.home` when he lost two homes since that graph was built. `known`: whether the new graph has a place.
/// `label` and `address`: what the id of the home was made of (`dwelling_key`); the site keeps them (`SiteState::houses`).
pub fn register_home(
    st: &mut WorldState,
    pid: PersonId,
    registered: Option<PlaceId>,
    home: Option<PlaceId>,
    known: impl Fn(PlaceId) -> bool,
    label: String,
    address: Option<Address>,
) {
    let Some(p) = st.people.get_mut(pid) else {
        return;
    };
    let site = p.core.site;
    let named = core::mem::replace(&mut p.ext.home, home);
    let Some(home) = home else { return };
    if let Some(s) = st.sites.get_mut(site) {
        s.houses.insert(home, House { label, address });
    }
    for old in [registered, named]
        .into_iter()
        .flatten()
        .filter(|h| !known(*h))
    {
        st.whereabouts.rehome(ActorId::Person(pid), old, home);
    }
}

/// The homes of a site's living residents at `by` (`home_on`) and whether each is a flat block
/// (w1 3.18.1): the first resident with an address decides, a flat number in it means a flat; a home
/// whose residents have no address has the site's housing (a town: flats).
fn flat_homes(st: &WorldState, site: SiteId, by: Instant) -> BTreeMap<PlaceId, bool> {
    let mut seen: BTreeMap<PlaceId, Option<bool>> = BTreeMap::new();
    for (_, p) in st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.is_at(site))
    {
        let Some(home) = home_on(st.seed, p, by) else {
            continue;
        };
        let flat = seen.entry(home).or_insert(None);
        *flat = flat.or(p.ext.address.as_ref().map(|a| a.flat.is_some()));
    }
    let urban = is_urban(st, site);
    seen.into_iter()
        .map(|(home, flat)| (home, flat.unwrap_or(urban)))
        .collect()
}

fn is_urban(st: &WorldState, site: SiteId) -> bool {
    st.sites.get(site).is_some_and(|s| s.town())
}

/// The places of a settlement a hazard can hit, with their buildings: every place of its graph, indoor and
/// outdoor, and the homes of its people (`site_places`). A scene takes a copy when it starts (we-links), so
/// both draw the hits of an event over the same places: these are the places as they are now. `graph`: the
/// place graph of the site (`WorldOracles::place_graph`); None = nobody gave one, only the homes are known.
pub fn home_places(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    site: SiteId,
    tech: TechTier,
    hsite: &hz::Site,
) -> Vec<PlaceInfo> {
    with_buildings(
        st,
        site,
        st.now,
        tech,
        hsite,
        &site_places(st, graph, site, st.now),
    )
}

/// The places of a site with the building of each. A place of a home has the building of that home
/// (`flat_homes`), any other place the housing of the site.
fn with_buildings(
    st: &WorldState,
    site: SiteId,
    by: Instant,
    tech: TechTier,
    hsite: &hz::Site,
    places: &[SitePlace],
) -> Vec<PlaceInfo> {
    let flats = flat_homes(st, site, by);
    let urban = is_urban(st, site);
    places
        .iter()
        .map(|p| {
            let flat = p.home.and_then(|h| flats.get(&h).copied()).unwrap_or(urban);
            let (class, roof) = building_class(tech, hsite, flat);
            PlaceInfo {
                id: p.id,
                indoor: p.indoor,
                home: p.home,
                ground_burns: p.ground_burns,
                class,
                roof,
            }
        })
        .collect()
}

/// Hazard dice of one site \[NEW\] (integration v2, life:WB-04): the world's hazard scope under
/// the site key, so two sites never draw the same uniforms for the same (day, tag, hour) key.
pub fn site_dice(seed: we_core::id::WorldSeed, site: SiteId) -> DiceSource {
    DiceSource::from_root(
        we_core::rng::Stream::root(seed).sub(site),
        DiceScope::Hazard,
    )
}

/// Hourly rows and month climate of the local days of a site read through the oracle.
struct OracleDays<'a> {
    wx: &'a dyn WeatherOracle,
    lat: f64,
    lon: f64,
    clock: DayClock,
    /// The middle of the land that feeds the river of the site.
    feeds: Option<(f64, f64)>,
    /// Catch-up days the oracle could not give, each with its gap code (reported after the step).
    missing: core::cell::RefCell<Vec<(&'static str, WorldDay)>>,
}

impl OracleDays<'_> {
    fn month_of(&self, day: WorldDay) -> Option<MonthClimate> {
        self.wx
            .month_climate(self.lat, self.lon, self.clock.day_start(LocalDay(day)))
    }
    /// The hours that start within a day the stepper can run, or the gap code of what the oracle lacks: a day
    /// without its month climate is as unknown as one without rows, no other day's month stands in.
    fn read(&self, day: WorldDay) -> Result<DayHours, &'static str> {
        let start = |d: i64| self.clock.day_start(LocalDay(d));
        let rows = hours_between(self.wx, self.lat, self.lon, start(day), start(day + 1))
            .filter(|h| !h.is_empty())
            .ok_or("sim.hazards.no_hourly_weather")?;
        self.month_of(day)
            .map(|_| rows)
            .ok_or("sim.hazards.no_month_climate")
    }
}

impl hz::WeatherSource for OracleDays<'_> {
    fn hours(&self, day: WorldDay) -> DayHours {
        self.read(day).unwrap_or_else(|code| {
            self.missing.borrow_mut().push((code, day));
            DayHours::default()
        })
    }
    /// A day without a month has no `hours` either, and `step_day` reads nothing of such a day: the
    /// month without any numbers is never used.
    fn month(&self, day: WorldDay) -> MonthClimate {
        self.month_of(day).unwrap_or_default()
    }
    fn upstream(&self, day: WorldDay) -> Option<(f64, f64)> {
        let (lat, lon) = self.feeds?;
        let start = |d: i64| self.clock.day_start(LocalDay(d));
        hours_between(self.wx, lat, lon, start(day), start(day + 1))?.heat_and_fall()
    }
}

/// A strike reads no weather: all it needs of it is in the event.
struct NoWeather;

impl hz::WeatherSource for NoWeather {
    fn hours(&self, _: WorldDay) -> DayHours {
        DayHours::default()
    }
    fn month(&self, _: WorldDay) -> MonthClimate {
        MonthClimate::default()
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
fn home_of<'a>(
    place: &'a Place,
    by_id: &BTreeMap<PlaceId, &'a Place>,
    homes: &BTreeSet<PlaceId>,
) -> Option<PlaceId> {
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
/// `left`, is no place any more: a ruin its people left before (`site_places`).
pub(crate) fn places_of(
    graph: Option<&PlaceGraph>,
    homes: &BTreeSet<PlaceId>,
    left: &BTreeSet<PlaceId>,
    gone: impl Fn(&Place) -> bool,
) -> Vec<SitePlace> {
    let mut out: BTreeMap<PlaceId, SitePlace> = homes
        .iter()
        .map(|h| {
            (
                *h,
                SitePlace {
                    id: *h,
                    indoor: true,
                    home: Some(*h),
                    ground_burns: false,
                },
            )
        })
        .collect();
    if let Some(g) = graph {
        let by_id: BTreeMap<PlaceId, &Place> = g.places.iter().map(|p| (p.id, p)).collect();
        for p in &g.places {
            let home = home_of(p, &by_id, homes);
            if home.is_none() && (gone(p) || home_of(p, &by_id, left).is_some()) {
                continue;
            }
            out.insert(
                p.id,
                SitePlace {
                    id: p.id,
                    indoor: p.is_indoors(),
                    home,
                    ground_burns: hz::ground_burns(p.kind),
                },
            );
        }
    }
    out.into_values().collect()
}

/// The places of a site at `by` (`places_of`): its graph and the homes its living residents have then
/// (`home_on`). The graph can still have buildings that fell since it was built: a dwelling lost at `by` or
/// before (its people left it, or `wide.damage` has it as a ruin) and any place wrecked on an earlier day
/// (`HazardLedger.damage`) is not among the places. Who stands in one is under the open sky.
pub(crate) fn site_places(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    site: SiteId,
    by: Instant,
) -> Vec<SitePlace> {
    let mut homes: BTreeSet<PlaceId> = BTreeSet::new();
    let mut left: BTreeSet<PlaceId> = BTreeSet::new();
    for (_, p) in st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.is_at(site))
    {
        let home = home_on(st.seed, p, by);
        homes.extend(home);
        left.extend(p.ext.home.filter(|h| Some(*h) != home));
    }
    let s = st.sites.get(site);
    let today = s.map(|s| s.clock(st.epoch).local(by).day.0);
    let ruin = |a: &Address| {
        s.and_then(|s| s.wide.damage.get(&a.to_string()))
            .is_some_and(|d| d.level >= hz::DISPLACE_LEVEL && d.at <= by)
    };
    let fallen = |p: &Place| {
        s.and_then(|s| s.hazards.damage.get(&p.id))
            .is_some_and(|d| d.level >= hz::DISPLACE_LEVEL && today.is_some_and(|t| d.day < t))
    };
    places_of(graph, &homes, &left, |p| {
        p.address.as_ref().is_some_and(ruin) || fallen(p)
    })
}

/// \[NEW\] Whether the ledger has the place as a ruin now: no roof, no work.
pub(crate) fn place_ruined(st: &WorldState, site: SiteId, place: PlaceId) -> bool {
    st.sites
        .get(site)
        .and_then(|s| hz::damage_of(&s.hazards, place))
        .is_some_and(|d| d.level >= hz::DISPLACE_LEVEL)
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
    at > st.now
        && st
            .sites
            .get(site)
            .is_some_and(|s| matches!(s.lod, Lod::Active | Lod::Scene))
}

/// Where a person of the site stands at `by`, among its `places` of that instant (`site_places`).
/// `when` is the instant asked for on a day the people of the site were stepped through (`was_lived`): the
/// trail of the whereabouts registry tells where he was then (`spot_at`). None = any other day: nobody moved
/// its people and the registry tells of another time, so they are at home (`home_on`); but who is held by a
/// scene is where it has him, a soldier stands in the camp of the settlement (`polity::muster_place`), or is away
/// where none is known, and a prisoner sits in the guard house. Until the place graph is rebuilt the
/// registry can still have a person in a home he lost before: he lives in the next one by then. The rebuild
/// puts that one into his trail (`register_home`).
pub(crate) fn stand_of(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    places: &[SitePlace],
    pid: PersonId,
    by: Instant,
    when: Option<Instant>,
) -> Stand {
    let Some(p) = st.people.get(pid) else {
        return Stand::Unknown;
    };
    if p.on_road() {
        return Stand::Away;
    }
    let home = home_on(st.seed, p, by);
    let here = match when {
        Some(t) => match st.whereabouts.spot_at(ActorId::Person(pid), t) {
            Some(Spot::At(place)) => Some(place),
            Some(Spot::OnTheWay) => return Stand::Road,
            Some(Spot::Away) => return Stand::Away,
            None if p.ext.squad.is_some() && crate::polity::muster_place(graph).is_none() => {
                return Stand::Away
            }
            None => None,
        },
        None if p.scene_held.is_some() => match st.whereabouts.where_is(ActorId::Person(pid)) {
            Some(w) if w.transit.is_some() => return Stand::Road,
            w => w.map(|w| w.place),
        },
        None if p.ext.squad.is_some() => match crate::polity::muster_place(graph) {
            Some(camp) => Some(camp),
            None => return Stand::Away,
        },
        None if crate::law::in_custody(st, pid) => {
            Some(crate::law::guard_place(st.seed, p.core.site))
        }
        None => home,
    };
    let Some(here) = here else {
        return Stand::Unknown;
    };
    let find = |id: PlaceId| {
        places
            .binary_search_by_key(&id, |p| p.id)
            .ok()
            .map(|i| places[i])
    };
    let mut spot = find(here);
    if let Some(lost) = p.ext.home.filter(|h| Some(*h) != home) {
        spot = spot
            .filter(|_| !is_part_of(graph, here, lost))
            .or_else(|| home.and_then(find));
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
            by_id
                .get(&place)
                .is_some_and(|p| home_of(p, &by_id, &BTreeSet::from([home])).is_some())
        })
}

/// \[NEW\] The gaps of the people a hazard found in no known place (`Stand::Unknown`), one for each person and site
/// (DECISIONS 65): whoever is lost later is not hidden by the first one. Who is held by a scene is no gap, the
/// scene knows where he is.
pub(crate) fn no_place_gaps(
    st: &mut WorldState,
    site: SiteId,
    unplaced: BTreeSet<PersonId>,
) -> Vec<SimEvent> {
    unplaced
        .into_iter()
        .filter_map(|pid| st.gap(NO_PLACE_GAP, format!("{pid:?}:{site:?}")))
        .collect()
}

/// \[NEW\] What the hazards need to know of the ground of a site, read from the planet once and kept with it. The one
/// reader of it. Err = it cannot be read; the gap when it was not reported before.
pub(crate) fn site_facts(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
) -> Result<hz::Site, Option<SimEvent>> {
    let Some(s) = st.sites.get(site) else {
        return Err(None);
    };
    if let Some(x) = &s.hazard_site {
        return Ok(x.clone());
    }
    let (lat, lon) = (s.lat, s.lon);
    let Some(model) = or.model.as_ref() else {
        return Err(st.gap("sim.hazards.no_planet", format!("{site:?}")));
    };
    match hz::site_of(&model.planet, lat, lon) {
        Ok(x) => {
            if let Some(s) = st.sites.get_mut(site) {
                s.hazard_site = Some(x.clone());
            }
            Ok(x)
        }
        Err(e) => Err(st.gap("sim.hazards.site", format!("{site:?}:{e}"))),
    }
}

/// \[NEW\] The hearths of a site at `by`: a dwelling is one home however many rooms it has, and its fire starts at its
/// entry place.
pub(crate) fn hearths_of(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    by: Instant,
) -> Vec<hz::Hearth> {
    // Who makes no fire, or has no air for one, has none that gets loose.
    if !crate::fires::makes_fire(st, or, site) {
        return Vec::new();
    }
    site_places(st, or.place_graph(site), site, by)
        .iter()
        .filter(|p| p.home == Some(p.id) && p.indoor)
        .map(|p| hz::Hearth {
            home: p.id,
            place: p.id,
        })
        .collect()
}

/// Whom a step of the ledger meets.
#[derive(Copy, Clone)]
enum Crowd {
    /// Nobody: hazards are drawn, with the fires of the hearths.
    Hearths,
    /// Nobody: an event that meets no people.
    Nobody,
    Residents,
    /// One person a scene gave back.
    Only(PersonId),
}

/// What the hazards know of a settlement at any step on its ledger, that of the day and that of a scene alike.
pub struct SiteRules {
    pub tables: hz::HazardTables,
    dice: DiceSource,
    params: hz::HazardParams,
    day_min: i64,
    settle_km: f64,
    tech: TechTier,
}

impl SiteRules {
    /// `settle_km`: the radius of its disc (`sim_footprint_km`).
    pub fn of(
        seed: WorldSeed,
        site: SiteId,
        hsite: &hz::Site,
        day_min: i64,
        settle_km: f64,
        tech: TechTier,
        params: hz::HazardParams,
    ) -> SiteRules {
        SiteRules {
            tables: hz::tables_for(hsite, day_min as f64),
            dice: site_dice(seed, site),
            params,
            day_min,
            settle_km,
            tech,
        }
    }

    /// The one builder of a `SettlementCtx`.
    pub fn ctx<'a>(
        &'a self,
        site: &'a hz::Site,
        weather: &'a dyn hz::WeatherSource,
        places: &'a [PlaceInfo],
        people: &'a [PersonInfo],
        hearths: &'a [hz::Hearth],
    ) -> hz::SettlementCtx<'a> {
        hz::SettlementCtx {
            site,
            tables: &self.tables,
            weather,
            day_min: self.day_min,
            settle_km: self.settle_km,
            tech: self.tech,
            places,
            people,
            hearths,
            dice: &self.dice,
            params: &self.params,
        }
    }
}

/// What runs on the ledger of a site.
type Step<'a> =
    &'a dyn Fn(&mut hz::HazardLedger, &hz::SettlementCtx<'_>, hz::Stands<'_>) -> Vec<WorldEffect>;

/// \[NEW\] The places, people and hearths of the site at `at` and where each person stands then (`SiteRules::ctx`), for
/// one step `run` on its ledger. `lived`: the people of the site were stepped through `at`; who
/// passed that hour off screen (`acts_from`) was at home all the same. `planet`: the strikes of the planet schedule for
/// a draw. The gaps come first in the result, then the effects, which the caller applies.
#[allow(clippy::too_many_arguments)]
fn settle_site(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    lived: bool,
    hsite: &hz::Site,
    weather: &dyn hz::WeatherSource,
    planet: Vec<hz::HazardEvent>,
    crowd: Crowd,
    run: Step<'_>,
) -> (Vec<SimEvent>, Vec<WorldEffect>) {
    let Some((day_min, tech)) = st.sites.get(site).map(|s| (i64::from(s.day_min()), s.tech)) else {
        return Default::default();
    };
    let params = match hz::HazardParams::from_config(&or.cfg.hazards) {
        Ok(p) => p,
        Err(e) => {
            return (
                st.gap("sim.hazards.config", e.to_string())
                    .into_iter()
                    .collect(),
                Vec::new(),
            )
        }
    };
    let graph = or.place_graph(site);
    let residents = st.residents(site);
    let settle_km = sim_footprint_km(residents.len());
    let mut rules = SiteRules::of(st.seed, site, hsite, day_min, settle_km, tech, params);
    rules.tables.planet = planet;
    let hearths = if matches!(crowd, Crowd::Hearths) {
        hearths_of(st, or, site, at)
    } else {
        Vec::new()
    };
    let (spots, met) = match crowd {
        Crowd::Hearths | Crowd::Nobody => (Vec::new(), Vec::new()),
        Crowd::Residents => (site_places(st, graph, site, at), residents.clone()),
        Crowd::Only(pid) => (site_places(st, graph, site, at), vec![pid]),
    };
    let places = with_buildings(st, site, at, tech, hsite, &spots);
    let alone = matches!(crowd, Crowd::Only(_));
    let mut ledger = st
        .sites
        .get_mut(site)
        .map(|s| core::mem::take(&mut s.hazards))
        .unwrap_or_default();
    let unplaced = core::cell::RefCell::new(BTreeSet::new());
    let fx = {
        let world: &WorldState = st;
        // Where somebody is at the instant of the event: who acts by himself since later was at home then.
        let stand = |pid: PersonId| {
            let when = world
                .people
                .get(pid)
                .is_some_and(|p| alone || (lived && p.ext.acts_from <= at))
                .then_some(at);
            stand_of(world, graph, &spots, pid, at, when)
        };
        let people: Vec<PersonInfo> = met
            .iter()
            .filter_map(|pid| world.people.get(*pid).map(|p| (*pid, p)))
            .map(|(pid, p)| {
                let (height_m, mass_kg) = p
                    .body
                    .as_ref()
                    .map_or((1.7, 70.0), |b| (b.profile.cm / 100.0, b.profile.kg));
                PersonInfo {
                    id: pid,
                    place: match stand(pid) {
                        Stand::In(spot) => Some(spot.id),
                        _ => None,
                    },
                    home: home_on(world.seed, p, at),
                    height_m,
                    mass_kg,
                    alive: p.core.alive && p.core.dies > at && p.core.born <= at,
                    in_scene: !alone && p.scene_held.is_some(),
                }
            })
            .collect();
        let stands = |who: &PersonInfo, _: hz::AbsMinute| match stand(who.id) {
            Stand::In(spot) => hz::PersonSpot::In(spot.id),
            Stand::Road => hz::PersonSpot::Open,
            Stand::Away => hz::PersonSpot::Away,
            Stand::Unknown => {
                // The scene that holds a person knows where he is.
                if !who.in_scene {
                    unplaced.borrow_mut().insert(who.id);
                }
                hz::PersonSpot::Open
            }
        };
        let ctx = rules.ctx(hsite, weather, &places, &people, &hearths);
        run(&mut ledger, &ctx, &stands)
    };
    if let Some(s) = st.sites.get_mut(site) {
        s.hazards = ledger;
    }
    (no_place_gaps(st, site, unplaced.into_inner()), fx)
}

/// The instant `years` (Julian, since the epoch) after the world began. None = outside the timeline.
fn instant_of(epoch: &Epoch, years: f64) -> Option<Instant> {
    epoch.instant_at_seconds(years * JULIAN_YEAR_SECONDS).ok()
}

/// \[NEW\] The strikes of the planet schedule that reach a site in `[from, to)`, each with its instant. Of an eruption the
/// weather is not known yet (`hz::in_weather`).
fn planet_events(
    st: &WorldState,
    cw: &CataclysmWorld,
    site: SiteId,
    hsite: &hz::Site,
    from: Instant,
    to: Instant,
) -> Result<Vec<(Instant, hz::HazardEvent)>, QueryError> {
    let Some(s) = st.sites.get(site) else {
        return Ok(Vec::new());
    };
    let (t0, t1) = (years_of(&st.epoch, from).max(0.0), years_of(&st.epoch, to));
    if t1 < t0 {
        return Ok(Vec::new());
    }
    let (day_min, dice) = (i64::from(s.day_min()), site_dice(st.seed, site));
    let mut out = Vec::new();
    for n in cw
        .nodes_at(s.lat, s.lon, t0, t1, hsite.query_site())?
        .iter()
        .filter(|n| is_strike(n.channel))
    {
        let Some(t) = instant_of(&st.epoch, n.start).filter(|t| *t >= from && *t < to) else {
            continue;
        };
        out.extend(
            hz::planet_event(n, s.ledger_minute(st.epoch, t), hsite, day_min, &dice)
                .map(|ev| (t, ev)),
        );
    }
    Ok(out)
}

/// The signs of the eruptions to come that can be noticed at a site on the local day `day`.
fn volcano_signs(
    st: &WorldState,
    cw: &CataclysmWorld,
    site: SiteId,
    day: LocalDay,
) -> Result<Vec<hz::HazardEvent>, QueryError> {
    let Some(s) = st.sites.get(site) else {
        return Ok(Vec::new());
    };
    let clock = s.clock(st.epoch);
    let (t0, t1) = (
        years_of(&st.epoch, clock.day_start(day)).max(0.0),
        years_of(&st.epoch, clock.day_start(LocalDay(day.0 + 1))),
    );
    if t1 < t0 {
        return Ok(Vec::new());
    }
    let coming = cw.coming(s.lat, s.lon, t0, t1, Kind::Volcano, Sign::GroundTremor)?;
    Ok(coming
        .iter()
        .filter_map(|c| {
            hz::volcano_signs(
                c,
                s.ledger_minute(st.epoch, instant_of(&st.epoch, c.t)?),
                day.0,
                i64::from(s.day_min()),
            )
        })
        .collect())
}

/// \[NEW\] Draws the hazards of the local day `day` into the ledger of the site, and those of the days before it that were
/// not drawn (at most `catch_up_days`; beyond that a gap): the site's own, the strikes of the planet
/// schedule and the fires of its homes. Nothing strikes yet; an event is told when it does. A day is drawn once. Without
/// weather, a planet or a config the day stays undrawn, with a gap.
pub(crate) fn draw_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let drawn = s.hazards.drawn();
    if drawn.is_some_and(|d| d >= day.0) {
        return out;
    }
    let (lat, lon, clock) = (s.lat, s.lon, s.clock(st.epoch));
    let Some(wx) = or.weather.as_ref() else {
        out.extend(st.gap("sim.hazards.no_weather", format!("{site:?}")));
        return out;
    };
    let hsite = match site_facts(st, or, site) {
        Ok(x) => x,
        Err(gap) => {
            out.extend(gap);
            return out;
        }
    };
    let src = OracleDays {
        wx: wx.as_ref(),
        lat,
        lon,
        clock,
        feeds: hsite.river.map(|r| (r.lat, r.lon)),
        missing: core::cell::RefCell::new(Vec::new()),
    };
    if let Err(code) = src.read(day.0) {
        out.extend(st.gap(code, format!("{site:?}")));
        return out;
    }
    let mut planet = Vec::new();
    if let Some(cw) = or.cataclysm.as_ref() {
        // a config that is refused ends the draw in `settle_site`
        let back = hz::HazardParams::from_config(&or.cfg.hazards).map_or(1, |p| p.catch_up_days);
        let first = drawn.map_or(day.0, |d| d + 1).max(day.0 - back + 1);
        let (from, to) = (
            clock.day_start(LocalDay(first)),
            clock.day_start(LocalDay(day.0 + 1)),
        );
        let asked = planet_events(st, cw, site, &hsite, from, to)
            .and_then(|strikes| Ok((strikes, volcano_signs(st, cw, site, day)?)));
        match asked {
            Ok((strikes, signs)) => {
                planet.extend(strikes.into_iter().map(|(_, ev)| ev));
                planet.extend(signs);
            }
            Err(e) => out.extend(st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}"))),
        }
    }
    let begun = clock.day_start(day).min(at);
    let (gaps, mut fx) = settle_site(
        st,
        or,
        site,
        begun,
        false,
        &hsite,
        &src,
        planet,
        Crowd::Hearths,
        &|ledger, ctx, _| hz::draw(ledger, ctx, day.0),
    );
    out.extend(gaps);
    for (code, d) in src.missing.take() {
        out.extend(st.gap(code, format!("{site:?}:d{d}")));
    }
    // The row of an event is written when it strikes: one of 14:30 has no business in the log at 00:00.
    fx.retain(|e| !matches!(e, WorldEffect::Event { .. }));
    out.extend(apply_world_effects_as(st, or, site, day, at, &fx, false));
    out
}

/// \[NEW\] Draws the day under way at every simulated site and settles what was due in it already: a world that begins,
/// a save that is opened, a site that comes into focus.
pub fn draw_open_days(st: &mut WorldState, or: &WorldOracles) -> Vec<(Instant, SimEvent)> {
    let now = st.now;
    let open: Vec<(SiteId, LocalDay, bool)> = st
        .sites
        .iter()
        .filter(|(_, s)| s.lod != Lod::Statistical)
        .map(|(id, s)| (id, s.clock(st.epoch).local(now).day, s.lod >= Lod::Active))
        .collect();
    let mut out = Vec::new();
    for (site, day, lived) in open {
        out.extend(
            draw_day(st, or, site, day, now)
                .into_iter()
                .map(|e| (now, e)),
        );
        out.extend(strike_due(st, or, site, now, lived));
    }
    out
}

/// \[NEW\] The drawn hazards of a site that are due by `until` strike, each at its own instant (DECISIONS 65). An event
/// from before the last settled midnight harms, but frightens nobody now.
pub(crate) fn strike_due(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    until: Instant,
    lived: bool,
) -> Vec<(Instant, SimEvent)> {
    let Some(s) = st.sites.get(site) else {
        return Vec::new();
    };
    let (to, fresh_from) = (
        s.ledger_minute(st.epoch, until),
        s.ledger_minute(st.epoch, s.daily_done),
    );
    strike_until(st, or, site, to, lived, fresh_from)
}

/// `strike_due` up to the ledger minute `to`; an event from `fresh_from` on frightens.
fn strike_until(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    to: i64,
    lived: bool,
    fresh_from: i64,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    loop {
        let next = st.sites.get(site).and_then(|s| {
            let ev = hz::next_due(&s.hazards, to)?;
            let at = s.clock(st.epoch).ledger_instant(ev.start);
            Some((ev, at))
        });
        let Some((ev, at)) = next else { return out };
        if at >= st.epoch.origin {
            let rows = strike_one(st, or, site, &ev, at, lived, ev.start >= fresh_from);
            out.extend(rows.into_iter().map(|e| (at, e)));
        } else if let Some(s) = st.sites.get_mut(site) {
            // Nothing happened before the world began.
            s.hazards.done.insert(ev.id.clone());
        }
    }
}

/// \[NEW\] A room that burns by what somebody did, as the moment that saw it tells it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RoomBurn {
    pub place: PlaceId,
    pub from: Instant,
    /// Until when it burns on; None = it is out.
    pub until: Option<Instant>,
    /// The share of what can burn in the room that is gone, 0..=1.
    pub burnt: f64,
    /// Whom that moment harms itself.
    pub spared: BTreeSet<PersonId>,
}

impl RoomBurn {
    /// A room somebody set on fire at `from`, which burns as long as a room burns.
    pub fn set(place: PlaceId, from: Instant) -> RoomBurn {
        RoomBurn {
            place,
            from,
            until: Some(from.saturating_add(room_burns())),
            burnt: 0.0,
            spared: BTreeSet::new(),
        }
    }
}

/// \[NEW\] A room burns by what somebody did: the world learns it now, as it learns of any house fire. A fire that burns
/// on, or took too much of the room to live in, strikes as an event of the ledger, with its harm to who is in the house,
/// its things, its repair and its news; one that was put out leaves the damage of the room alone.
pub fn room_burns_now(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    b: &RoomBurn,
) -> Vec<(Instant, SimEvent)> {
    let mut out: Vec<(Instant, SimEvent)> = Vec::new();
    if let Err(gap) = site_facts(st, or, site) {
        out.extend(gap.map(|e| (b.from, e)));
    }
    let epoch = st.epoch;
    let Some(s) = st.sites.get_mut(site) else {
        return out;
    };
    let day_min = i64::from(s.day_min()).max(1);
    let start = s.ledger_minute(epoch, b.from);
    let day = start.div_euclid(day_min);
    // A room that is on fire by the ledger is told already; somebody may have put it out.
    if hz::burning_at(&s.hazards, b.place, start) {
        if b.until.is_none() {
            s.hazards.burning.remove(&b.place);
        }
        return out;
    }
    // Quarters of the room, as its damage is told. // [unverified]
    let level = (4.0 * b.burnt.clamp(0.0, 1.0)).ceil() as u8;
    if b.until.is_some() || level >= hz::DISPLACE_LEVEL {
        let end = b.until.map_or(start, |t| s.ledger_minute(epoch, t));
        let ev = hz::HazardEvent {
            id: format!("house_fire.d{day}.{}.m{start}", b.place),
            day,
            minute: start.rem_euclid(day_min),
            dur_min: (end - start).max(0),
            near: true,
            start,
            data: hz::HazardKind::HouseFire { place: b.place },
        };
        if hz::enter(&mut s.hazards, ev.clone(), &b.spared) {
            let rows = strike_one(st, or, site, &ev, b.from, true, true);
            out.extend(rows.into_iter().map(|e| (b.from, e)));
        }
        return out;
    }
    if level == 0 || hz::damage_of(&s.hazards, b.place).is_some_and(|d| d.level >= level) {
        return out;
    }
    let damage = hz::PlaceDamage {
        level,
        cause: hz::HazardCause::HouseFire,
        day,
    };
    s.hazards.damage.insert(b.place, damage);
    let fx = [WorldEffect::PlaceDamaged {
        event: format!("house_fire.d{day}.{}.m{start}", b.place),
        place: b.place,
        damage,
    }];
    let rows = apply_world_effects_as(st, or, site, LocalDay(day), b.from, &fx, true);
    out.extend(rows.into_iter().map(|e| (b.from, e)));
    out
}

/// \[NEW\] Whether the house of this place can be set on fire at `at`; else why not. Whether somebody has a flame at hand
/// his caller knows.
pub fn can_burn_house(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: PlaceId,
    at: Instant,
) -> Result<(), &'static str> {
    let Some(s) = st.sites.get(site) else {
        return Err("no_house_here");
    };
    if crate::air::in_open(or, site, place) {
        return Err("no_house_here");
    }
    if hz::burning_at(&s.hazards, place, s.ledger_minute(st.epoch, at)) {
        return Err("burns_already");
    }
    if hz::damage_of(&s.hazards, place).is_some_and(|d| d.level >= 4) {
        return Err("nothing_left_to_burn");
    }
    if crate::flood::at(st, site, place, at).is_some_and(|w| w.depth_m > 0.0) {
        return Err("too_wet");
    }
    let air = or.place(st, s.lat, s.lon, at);
    if air.is_some_and(|p| !we_core::air::open_fire_lives(p.o2_bar, p.pressure_bar)) {
        return Err("no_flame_in_this_air");
    }
    Ok(())
}

/// \[NEW\] One event of the ledger strikes the site at `at`: its places, its people, its news. The felt shocks after a
/// main one have no row of their own (`WorldEffect::Aftershocks` counts them). A site whose ground nobody has
/// read, or a refused config, leaves only the row of the event.
pub(crate) fn strike_one(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    ev: &hz::HazardEvent,
    at: Instant,
    lived: bool,
    fresh: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut fx = Vec::new();
    if ev.sequence().is_none() {
        fx.push(WorldEffect::Event { event: ev.clone() });
    }
    if let Some(hsite) = st.sites.get(site).and_then(|s| s.hazard_site.clone()) {
        let crowd = if hz::meets_people(ev) {
            Crowd::Residents
        } else {
            Crowd::Nobody
        };
        let (gaps, more) = settle_site(
            st,
            or,
            site,
            at,
            lived,
            &hsite,
            &NoWeather,
            Vec::new(),
            crowd,
            &|ledger, ctx, stands| hz::strike(ledger, ctx, stands, ev, fresh),
        );
        out.extend(gaps);
        fx.extend(more);
    }
    // on every path: whoever asks for the next one must not get this one again
    if let Some(s) = st.sites.get_mut(site) {
        s.hazards.done.insert(ev.id.clone());
    }
    stop_clocks(st, &fx, at, lived);
    out.extend(apply_world_effects_as(
        st,
        or,
        site,
        LocalDay(ev.day),
        at,
        &fx,
        lived,
    ));
    out
}

/// The hours of who dies at `at` and did not live them himself end there.
fn stop_clocks(st: &mut WorldState, fx: &[WorldEffect], at: Instant, lived: bool) {
    for e in fx {
        if let WorldEffect::Death { person, .. } = e {
            if !lived || st.people.get(*person).is_some_and(|p| p.ext.acts_from > at) {
                crate::daily::end_clock(st, *person, at);
            }
        }
    }
}

/// \[NEW\] The gaps of a day that was drawn: no place graph (`NO_GRAPH_GAP`), and who is in no known place at `at`
/// (`NO_PLACE_GAP`).
pub(crate) fn place_gaps(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    lived: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    if st
        .sites
        .get(site)
        .is_none_or(|s| s.hazards.drawn().is_none())
    {
        return out;
    }
    let graph = or.place_graph(site);
    let spots = site_places(st, graph, site, at);
    let lost = |pid: &PersonId| {
        let free = st.people.get(*pid).is_some_and(|p| p.scene_held.is_none());
        free && matches!(
            stand_of(st, graph, &spots, *pid, at, lived.then_some(at)),
            Stand::Unknown
        )
    };
    let unplaced: BTreeSet<PersonId> = st.residents(site).into_iter().filter(lost).collect();
    if graph.is_none() {
        out.extend(st.gap(NO_GRAPH_GAP, format!("{site:?}")));
    }
    out.extend(no_place_gaps(st, site, unplaced));
    out
}

/// \[NEW\] The next instant after `after` at which a drawn hazard strikes a simulated site.
pub fn next_strike(st: &WorldState, site: SiteId, after: Instant) -> Option<Instant> {
    let s = st.sites.get(site).filter(|s| s.lod != Lod::Statistical)?;
    let clock = s.clock(st.epoch);
    hz::next_start(&s.hazards, clock.ledger_minute(after))
        .map(|m| clock.ledger_instant(m))
        .filter(|t| *t > after)
}

/// \[NEW\] The next instant after `after` at which the hazards of a site have something to do: a strike, or the local
/// midnight that draws the next day.
pub fn next_stop(st: &WorldState, site: SiteId, after: Instant) -> Option<Instant> {
    let clock = st.sites.get(site)?.clock(st.epoch);
    let midnight = clock.day_start(LocalDay(clock.local(after).day.0 + 1));
    Some(next_strike(st, site, after).map_or(midnight, |t| t.min(midnight)))
}

/// \[NEW\] The hazards of `[since, to]` that struck the site while a scene held a person and that neither the scene nor the
/// world has settled for him, such as one of the very minute he leaves. They meet him where he was; they damage and
/// tell nothing a second time. An older one has had its fear in the scene.
pub fn settle_held(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    since: Instant,
    to: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    let Some(site) = st
        .people
        .get(pid)
        .filter(|p| p.core.alive && !p.on_road())
        .map(|p| p.core.site)
    else {
        return out;
    };
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let Some(hsite) = s.hazard_site.clone() else {
        return out;
    };
    let clock = s.clock(st.epoch);
    let (from, last) = (clock.ledger_minute(since), clock.ledger_minute(to));
    let l = &s.hazards;
    let missed = |e: &&hz::HazardEvent| {
        e.start >= from
            && e.start <= last
            && hz::meets_people(e)
            && l.done.contains(&e.id)
            && !l.applied.get(&e.id).is_some_and(|a| a.contains(&pid))
    };
    let mut events: Vec<hz::HazardEvent> = l.events.iter().filter(missed).cloned().collect();
    events.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
    for ev in events {
        let at = clock.ledger_instant(ev.start);
        let (gaps, fx) = settle_site(
            st,
            or,
            site,
            at,
            true,
            &hsite,
            &NoWeather,
            Vec::new(),
            Crowd::Only(pid),
            &|ledger, ctx, stands| hz::strike_late(ledger, ctx, stands, &ev, ev.start == last),
        );
        out.extend(gaps.into_iter().map(|e| (at, e)));
        out.extend(
            apply_world_effects_as(st, or, site, LocalDay(ev.day), at, &fx, true)
                .into_iter()
                .map(|e| (at, e)),
        );
    }
    out
}

/// The local hazards of `site` over the local day `day` (the day that just ended at `at`): `local_day_timed` without the
/// instants.
pub fn local_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    local_day_timed(st, or, site, day, at)
        .into_iter()
        .map(|(_, e)| e)
        .collect()
}

/// \[NEW\] Draws and settles the local hazards of a whole local day that is over at `at`, with those of the days before
/// it that were not settled, for a site the clock does not drive hour by hour. Every event strikes at its own minute and
/// meets each person where he was then (`stand_of`, DECISIONS 65).
pub fn local_day_timed(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let lived = was_lived(st, site, at);
    local_day_as(st, or, site, day, at, lived)
}

/// `local_day_timed` for a caller that knows whether the people of the site were stepped through the day (`lived`). The
/// damaged buildings are worked on also on a day whose weather nobody knows.
pub(crate) fn local_day_as(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    lived: bool,
) -> Vec<(Instant, SimEvent)> {
    let mut out: Vec<(Instant, SimEvent)> = draw_day(st, or, site, day, at)
        .into_iter()
        .map(|e| (at, e))
        .collect();
    let ready = st
        .sites
        .get(site)
        .filter(|s| s.hazards.drawn().is_some_and(|d| d >= day.0))
        .map(|s| i64::from(s.day_min()));
    if let Some(day_min) = ready {
        out.extend(strike_until(
            st,
            or,
            site,
            (day.0 + 1) * day_min - 1,
            lived,
            day.0 * day_min,
        ));
        out.extend(
            place_gaps(st, or, site, at, lived)
                .into_iter()
                .map(|e| (at, e)),
        );
        if let Some(s) = st.sites.get_mut(site) {
            s.hazards.close_day(day.0);
        }
    }
    out.extend(
        wide::repair(st, or, site, day, at)
            .into_iter()
            .map(|e| (at, e)),
    );
    out
}

/// Stored fear (0..100) of a panic \[NEW\]: the panic arousal floor (`arousal_fear_level`, 0.9 = 90),
/// for the daily pass and for scenes. None = the config has no panic level, a gap for the caller.
pub fn panic_fear(or: &WorldOracles) -> Option<f64> {
    or.body
        .cfg
        .arousal_fear_level
        .get(&FearState::Panic)
        .map(|level| 100.0 * level)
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
pub(crate) fn frighten(
    st: &mut WorldState,
    or: &WorldOracles,
    at: Instant,
    source: &str,
    fear: impl IntoIterator<Item = (PersonId, f64)>,
) -> Vec<SimEvent> {
    let now = at.minute().0;
    let dice = DiceSource::new(st.seed, DiceScope::Hazard);
    let mut out = Vec::new();
    let mut raised = Vec::new();
    for (who, x) in fear {
        let mut x = we_mind::mind::morale::round3(x);
        if !st
            .people
            .get(who)
            .is_some_and(|p| p.core.alive && x > p.mind.fear.at(now, &or.mind.morale))
        {
            continue;
        }
        if x >= 100.0 * we_checks::saves::MIN_ROLLED_RISK {
            match crate::action::sheet_of(st, or, who, at) {
                Ok(Some(sheet)) => match or.judge.save_fear(
                    &sheet,
                    x.min(100.0),
                    &dice,
                    &RollKey::new(("hazard_fear", source, who, now)),
                ) {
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
        let Some(p) = st.people.get_mut(who) else {
            continue;
        };
        out.push(SimEvent::Mind(we_mind::effects::raise_fear(
            &mut p.mind,
            who,
            now,
            x,
            &or.mind,
        )));
        raised.push(who);
    }
    break_off(st, or, at, &raised);
    out
}

/// \[NEW\] Something wakes a person and ends what he is at: he decides again at this minute.
fn interrupt(st: &mut WorldState, or: &WorldOracles, pid: PersonId, at: Instant) {
    let (ctx, now) = (st.step_ctx(pid, at), at.minute().0);
    let Some(p) = st.people.get_mut(pid) else {
        return;
    };
    if let Some(b) = p.body.as_mut().filter(|b| b.asleep()) {
        b.wake(
            we_body::types::Cause::Forced,
            &ctx,
            &or.body,
            &mut Vec::new(),
        );
    }
    p.ext.woke = p.ext.woke.min(now);
    let old = p.plan.busy_until;
    p.plan.busy_until = old.min(now);
    st.schedule_wake(pid, Some(old));
    crate::air::leave_fire(st, pid, at);
}

/// \[NEW\] (spec-mind-perc:F4) Ends the current action of the people whose fear calls for flight and
/// who have somewhere to run, and wakes them, so the NPC loop decides again at this minute. The
/// hazards of the night find most people asleep until morning, and fear halves every
/// 10 minutes: without this no decision ever saw it. People the NPC loop drives, and those a controller
/// drives: he is asked, whether they have somewhere to run or not. An action that ends by now is left alone. we-world also calls it for people a scene released (at its end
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
    let driven = |st: &WorldState, pid: PersonId| {
        let own = |p: &Person| {
            matches!(p.control, crate::state::ControlKind::External(_))
                && p.core.alive
                && p.scene_held.is_none()
                && p.ext.squad.is_none()
        };
        st.people.get(pid).is_some_and(own) && !crate::law::in_custody(st, pid)
    };
    let run: Vec<PersonId> = who
        .iter()
        .copied()
        .filter(|pid| {
            st.people.get(*pid).is_some_and(|p| {
                p.plan.busy_until > now && p.mind.fear.at(now, morale) >= morale.flee_threshold
            })
        })
        .filter(|pid| driven(&*st, *pid) || crate::action::flee_target(st, or, *pid, t).is_some())
        .collect();
    if run.is_empty() {
        return;
    }
    let acting: BTreeSet<PersonId> = crate::agents::actors(st, None).into_iter().collect();
    for pid in run {
        if !acting.contains(&pid) && !driven(&*st, pid) {
            continue;
        }
        interrupt(st, or, pid, t);
    }
}

/// Cause of a hazard death as the event log names it, for the daily pass and for a death in a scene.
pub fn death_code(cause: hz::DeathCause) -> String {
    format!("{cause:?}").to_lowercase()
}

/// \[NEW\] The word of a cause in events and news: its serde name.
fn cause_code(c: hz::HazardCause) -> &'static str {
    use hz::HazardCause as C;
    match c {
        C::Quake => "quake",
        C::Tsunami => "tsunami",
        C::Eruption => "eruption",
        C::Landslide => "landslide",
        C::Mudflow => "mudflow",
        C::Avalanche => "avalanche",
        C::Storm => "storm",
        C::Flood => "flood",
        C::Lightning => "lightning",
        C::Wildfire => "wildfire",
        C::HouseFire => "house_fire",
        C::Drought => "drought",
        C::Blast => "blast",
    }
}

/// `counters` go from a person to the world, one row of `SimEvent::ItemsLost`.
fn lose_goods(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    lost: Vec<(GoodId, u32)>,
    cause: hz::HazardCause,
    at: Instant,
) -> Vec<SimEvent> {
    if lost.is_empty() {
        return Vec::new();
    }
    let fx: Vec<Effect> = lost
        .iter()
        .map(|(g, n)| Effect::Thing {
            from: Party::Person(pid),
            to: Party::World,
            good: g.clone(),
            count: i32::try_from(*n).unwrap_or(i32::MAX),
        })
        .collect();
    match apply_effects(st, or, &fx, None, at) {
        Ok(mut ev) => {
            ev.push(SimEvent::ItemsLost {
                who: pid,
                goods: lost.iter().map(|(g, _)| g.as_str().to_string()).collect(),
                cause: cause_code(cause).to_string(),
            });
            ev
        }
        Err(e) => st
            .gap("sim.hazards.items", format!("{pid:?}:{e}"))
            .into_iter()
            .collect(),
    }
}

/// \[NEW\] What the loss of the home takes from one resident, once per person and home. Fire takes all his counters that
/// are no worn gear, and his larder lies in it as long as a room burns; rubble and water cost him the larder. Who was
/// out has with him what he carries as things.
fn home_goods_lost(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    cause: hz::HazardCause,
    at: Instant,
) -> Vec<SimEvent> {
    let fire = matches!(
        cause,
        hz::HazardCause::HouseFire | hz::HazardCause::Lightning | hz::HazardCause::Wildfire
    );
    let Some(p) = st.people.get(pid) else {
        return Vec::new();
    };
    let lost: Vec<(GoodId, u32)> = p
        .econ
        .stock
        .0
        .iter()
        .filter(|(g, n)| fire && **n > 0 && crate::gear::spec(g.as_str()).is_none())
        .map(|(g, n)| (g.clone(), *n))
        .collect();
    let food: BTreeSet<String> = p
        .econ
        .larder
        .0
        .iter()
        .map(|lot| lot.spec.as_str().to_string())
        .collect();
    let mut out = lose_goods(st, or, pid, lost, cause, at);
    if food.is_empty() {
        return out;
    }
    if fire {
        crate::larder::burn(st, or, pid, room_burns(), at);
    } else {
        crate::larder::throw_out(st, pid, Sink::Ground);
    }
    out.push(SimEvent::ItemsLost {
        who: pid,
        goods: food.into_iter().collect(),
        cause: cause_code(cause).to_string(),
    });
    out
}

/// \[NEW\] Who was in a burning building and is alive after the harm was drawn got out of it: he is awake, and in the
/// nearest place in the open. Who moved on since then, or is in a scene, is where that has him.
fn out_of_fire(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: PlaceId,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(roads) = or.roads.as_ref() else {
        return out;
    };
    for pid in crate::agents::people_at(st, place, at) {
        let who = ActorId::Person(pid);
        let here = st
            .people
            .get(pid)
            .is_some_and(|p| p.core.alive && p.scene_held.is_none() && p.core.site == site);
        let since = |m: &we_space::whereabouts::MoveEvent| m.person == who && m.t > at;
        if !here || st.whereabouts.events_since(at, None).into_iter().any(since) {
            continue;
        }
        let Some(to) = roads.nearest_outdoor(pid, site, place) else {
            continue;
        };
        out.extend(crate::daily::ready_to_act(st, or, pid, at));
        if st.people.get(pid).is_some_and(|p| p.core.alive) {
            st.whereabouts.relocate(who, to, None, at);
            out.push(SimEvent::OutOfFire {
                who: pid,
                from: place,
                to,
                at,
            });
            // The heat wakes any sleeper, whatever he was at is over, and he is asked what he does now.
            let up = |p: &Person| p.body.as_ref().is_some_and(|b| b.vit.conscious());
            if st.people.get(pid).is_some_and(up) {
                interrupt(st, or, pid, at);
            }
        }
    }
    out
}

/// \[NEW\] The air in a room that burns.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BurningRoom {
    pub kelvin: f64,
    /// Share of oxygen in it.
    pub o2_share: f64,
}

/// \[NEW\] The air in an indoor place of a site that is on fire at `at` by the ledger of hazards. None = it does not burn,
/// or lies in the open.
pub fn burning_room(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: PlaceId,
    at: Instant,
) -> Option<BurningRoom> {
    let s = st.sites.get(site)?;
    if !hz::burning_at(&s.hazards, place, s.ledger_minute(st.epoch, at)) {
        return None;
    }
    let indoors = or.place_graph(site)?.place(place).ok()?.is_indoors();
    let fire = we_contracts::makeup::fire();
    indoors.then_some(BurningRoom {
        kelvin: fire.room_k,
        o2_share: fire.room_o2,
    })
}

/// \[NEW\] How long a room burns.
pub fn room_burns() -> Span {
    Span::minutes(we_contracts::makeup::fire().room_min.ceil() as i64)
}

/// \[NEW\] Things without a known make-up that burn all the same: clothes, ropes, writings and lights by their kind, and
/// the wooden ones by their name (the words that the acts tables call flammable).
fn takes_fire(it: &we_contracts::items::Item) -> bool {
    const WOODEN: [&str; 8] = [
        "blanket", "branch", "cloth", "oil", "paper", "plank", "rag", "stick",
    ];
    matches!(
        it.kind,
        ItemKind::Clothing | ItemKind::Rope | ItemKind::Text | ItemKind::Light
    ) || WOODEN.contains(&it.spec.as_str())
}

/// \[NEW\] (w1 3.28 gear) Things lying in a place a hazard hit, with what lies in them: matter lies in the fire and the
/// laws say what is left of it (`remains::in_fire`), a thing of no known make-up that burns is broken; under rubble
/// (level 4) = broken, flooded = wet. Once per damage row, because a row is told only when it is new or worse.
fn things_hit(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: PlaceId,
    d: &hz::PlaceDamage,
    at: Instant,
) -> Vec<SimEvent> {
    use hz::HazardCause as C;
    let to = match d.cause {
        _ if burns(d.cause) => None,
        C::Flood | C::Tsunami => Some(ItemState::Wet),
        _ if d.level >= 4 => Some(ItemState::Broken),
        _ => return Vec::new(),
    };
    let burnt: BTreeSet<ItemId> = if to.is_none() {
        crate::remains::in_fire(st, place, at, at.saturating_add(room_burns()))
            .into_iter()
            .collect()
    } else {
        BTreeSet::new()
    };
    let ids: BTreeSet<ItemId> = st
        .items
        .at_place(place)
        .iter()
        .flat_map(|i| crate::remains::with_contents(st, i.id))
        .collect();
    let mut out = Vec::new();
    let mut unknown: BTreeSet<String> = BTreeSet::new();
    // Whose state changes; what lies in the fire as matter keeps its own.
    let hit: Vec<ItemId> = ids
        .into_iter()
        .filter(|id| {
            let Some(it) = st.items.get(*id) else {
                return false;
            };
            match to {
                None if it.lump.is_some() => false,
                None if takes_fire(it) => it.state != ItemState::Broken,
                None => {
                    unknown.insert(it.spec.as_str().to_string());
                    false
                }
                Some(ItemState::Wet) => it.state != ItemState::Wet,
                Some(_) => true,
            }
        })
        .collect();
    for spec in unknown {
        out.extend(st.gap("world.fire.no_matter", spec));
    }
    if hit.is_empty() && burnt.is_empty() {
        return out;
    }
    let goods: Vec<String> = burnt
        .iter()
        .chain(&hit)
        .filter_map(|id| st.items.get(*id))
        .map(|i| i.spec.as_str().to_string())
        .collect();
    let fx: Vec<Effect> = hit
        .iter()
        .map(|id| Effect::ItemState {
            item: *id,
            from: None,
            to: to.unwrap_or(ItemState::Broken),
        })
        .collect();
    if !fx.is_empty() {
        match apply_effects(st, or, &fx, None, at) {
            Ok(ev) => out.extend(ev),
            Err(e) => {
                out.extend(st.gap("sim.hazards.items", format!("{place:?}:{e}")));
                return out;
            }
        }
    }
    let (place, cause) = (place.to_string(), cause_code(d.cause).to_string());
    out.push(match to {
        None => SimEvent::ThingsBurnt {
            site,
            place,
            goods,
            cause,
        },
        Some(ItemState::Wet) => SimEvent::ThingsWet {
            site,
            place,
            n: u32::try_from(hit.len()).unwrap_or(u32::MAX),
        },
        Some(_) => SimEvent::ThingsLost {
            site,
            place,
            goods,
            cause,
        },
    });
    out
}

/// \[NEW\] The building of a damaged place and its address: its home, else the dwelling of its address, else the
/// outermost roof it is under, else (open ground) the place itself.
fn building_of(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    spots: &[SitePlace],
    site: SiteId,
    place: PlaceId,
) -> (PlaceId, Option<String>) {
    let in_graph = graph.and_then(|g| g.place(place).ok());
    let address = in_graph
        .and_then(|p| p.address.as_ref())
        .map(|a| a.to_string());
    if let Some(h) = spots.iter().find(|s| s.id == place).and_then(|s| s.home) {
        return (h, address);
    }
    if let Some(a) = &address {
        return (home_place_id(st.seed, site, a), address);
    }
    let (mut top, mut cur) = (place, in_graph);
    // A checked graph has no cycle of parents; the bound ends the walk in one that was not checked.
    for _ in 0..graph.map_or(0, |g| g.places.len()) {
        let Some(p) = cur.filter(|p| p.is_indoors()) else {
            break;
        };
        top = p.id;
        cur = p.parent.and_then(|q| graph.and_then(|g| g.place(q).ok()));
    }
    (top, None)
}

/// \[NEW\] A damaged place opens the repair of its building, or makes that repair longer.
fn open_repair(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
    spots: &[SitePlace],
    place: PlaceId,
    d: &hz::PlaceDamage,
) {
    let (building, address) = building_of(st, or.place_graph(site), spots, site, place);
    // without a graph the address is that of whoever lives there
    let address = address.or_else(|| address_at(st, site, building, at).map(|a| a.to_string()));
    let Some(s) = st.sites.get_mut(site) else {
        return;
    };
    let since = LocalDay(d.day);
    let r = s.wide.repair.entry(building).or_insert(wide::Repair {
        day: since,
        left: 0,
        places: BTreeSet::new(),
        address: None,
        opened: None,
    });
    r.day = r.day.max(since);
    r.left = r.left.max(wide::REPAIR_WORK[usize::from(d.level.min(4))]);
    r.places.insert(place);
    r.address = r.address.take().or(address);
    if d.level >= hz::DISPLACE_LEVEL {
        r.opened = None;
    }
    let left = r.left;
    crate::fabric::broken(st, building, left, burns(d.cause));
}

/// Whether what this hazard breaks goes up in flames.
fn burns(cause: hz::HazardCause) -> bool {
    use hz::HazardCause as C;
    matches!(cause, C::HouseFire | C::Lightning | C::Wildfire)
}

/// \[NEW\] A home that nobody mended falls: all that is left of it lies in the yard, and who lived there has lost it. The
/// wind does it that a sound house stands \[A\].
pub(crate) fn rotten_falls(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    home: PlaceId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let ours: Vec<PersonId> = (st.people.iter())
        .filter(|(_, p)| p.core.alive && p.is_at(site) && home_on(st.seed, p, at) == Some(home))
        .map(|(id, _)| id)
        .collect();
    if ours.is_empty() {
        crate::fabric::fall_in(st, home);
        return Vec::new();
    }
    let cause = hz::HazardCause::Storm;
    let damage = hz::PlaceDamage {
        level: 4,
        cause,
        day: day.0,
    };
    let Some(s) = st.sites.get_mut(site) else {
        return Vec::new();
    };
    s.hazards.damage.insert(home, damage);
    let event = format!("rotten.d{}.{home}", day.0);
    let lost = hz::Displaced {
        day: day.0,
        cause,
        home: Some(home),
    };
    let mut fx = vec![WorldEffect::PlaceDamaged {
        event: event.clone(),
        place: home,
        damage,
    }];
    fx.extend(ours.into_iter().map(|id| WorldEffect::Displaced {
        event: event.clone(),
        person: id,
        displaced: lost,
        inside: false,
    }));
    apply_world_effects(st, or, site, day, at, &fx)
}

/// The address of the people whose home is `building` just before `at`.
fn address_at(st: &WorldState, site: SiteId, building: PlaceId, at: Instant) -> Option<Address> {
    let before = at.saturating_add(Span::ms(-1));
    st.people
        .iter()
        .filter(|(_, p)| {
            p.core.alive && p.is_at(site) && home_on(st.seed, p, before) == Some(building)
        })
        .find_map(|(_, p)| p.ext.address)
}

/// \[NEW\] New homes for who lost one: address, lease, own knowledge.
fn rehouse(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    lost: &BTreeMap<PersonId, Address>,
) -> Vec<SimEvent> {
    let before: BTreeMap<PersonId, Option<Address>> = st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.is_at(site))
        .map(|(id, p)| (id, p.ext.address))
        .collect();
    // The lease ends with the home: nobody brings it to the kin who takes him in.
    for pid in lost.keys() {
        if let Some(p) = st.people.get_mut(*pid) {
            p.econ.home = None;
        }
    }
    let mut out = crate::homes::assign(st);
    let moved: BTreeSet<PersonId> = before
        .iter()
        .filter(|(id, a)| st.people.get(**id).is_some_and(|p| p.ext.address != **a))
        .map(|(id, _)| *id)
        .collect();
    out.extend(crate::homes::relet(st, or, site, &moved, day));
    let ids: Vec<PersonId> = moved.into_iter().collect();
    out.extend(crate::daily::own_life_of(st, &ids, at));
    out.extend(learn_loss(st, day, lost, at));
    out
}

/// \[NEW\] Everybody knows of the home he lost (confidence 0.95, importance 0.9 \[unverified\]).
fn learn_loss(
    st: &mut WorldState,
    day: LocalDay,
    lost: &BTreeMap<PersonId, Address>,
    at: Instant,
) -> Vec<SimEvent> {
    use we_perception::knowledge::{Learn, Value};
    use we_perception::KnowledgeError;
    let fact = match we_contracts::keys::FactId::new(format!("home.lost.d{}", day.0)) {
        Ok(f) => f,
        Err(e) => return st.gap("sim.hazards.own_loss", e).into_iter().collect(),
    };
    let mut out = Vec::new();
    for (pid, address) in lost {
        if !st.people.get(*pid).is_some_and(|p| p.core.alive) {
            continue;
        }
        let l = Learn::new(fact.clone(), Value::text(address.to_string()), at)
            .with_conf(0.95)
            .with_imp(0.9);
        match st.knowledge.learn(ActorId::Person(*pid), l) {
            // A suspended mind learns nothing.
            Ok(_) | Err(KnowledgeError::Dead) => {}
            Err(e) => out.extend(st.gap("sim.hazards.own_loss", format!("{pid:?}:{e}"))),
        }
    }
    out
}

/// A hazard wounds a person at `at`: his body is brought there first, by living the hours or, for a healthy one nobody
/// stepped, at rest. Returns the fear of the wound (0..100), if there is one. A body that is past `at` already (a missed
/// hour settled late) gets the wound as old as it is by now; what it bled in those hours is not taken from the
/// blood.
fn wound_at(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    wound: &we_contracts::effect::WoundSpec,
    at: Instant,
    lived: bool,
    out: &mut Vec<SimEvent>,
) -> Option<f64> {
    let p = st.people.get(pid).filter(|p| p.core.alive)?;
    if lived || crate::daily::is_unwell(p, or) {
        out.extend(crate::daily::catch_up_person(st, or, pid, at));
    } else {
        crate::daily::rest_person(st, pid, at);
    }
    let before = st
        .people
        .get(pid)
        .filter(|p| p.core.alive)?
        .body
        .as_ref()
        .map_or(0, |b| b.wounds.len());
    match apply_effects(
        st,
        or,
        &[Effect::Wound {
            who: ActorId::Person(pid),
            wound: wound.clone(),
        }],
        None,
        at,
    ) {
        Ok(ev) => out.extend(ev),
        Err(err) => out.extend(st.gap("sim.hazards.wound", format!("{pid:?}:{err}"))),
    }
    let p = st.people.get_mut(pid)?;
    let late = p.cursor.since(at).as_seconds_f64();
    let b = p.body.as_mut()?;
    // the body row the wound became (none for a severity-0 wound)
    let new = b.wounds.get_mut(before..)?;
    if late > 0.0 {
        for w in new.iter_mut() {
            w.age_s = late;
        }
    }
    let bw = b.wounds.get(before..)?.last()?;
    Some(we_body::arousal::threat_level(
        &we_body::arousal::ThreatKind::Strike(bw),
        &b.phys,
        b.blood_volume_l(),
        &or.body,
    ))
}

/// Applies the effects of the hazards of a site through the world's writers, for the local day `day` and at the instant
/// `at` of the event. \[NEW\]
/// (spec-mind-perc:F4, s07 8.5) A person the hazard threatened or wounded is frightened: their
/// stored fear (`mind.fear`) is raised at `at` to the strongest threat of the event, 100 x its
/// expected lethality at their place (as the scene's hazard fear) or the s06 threat level
/// of the wound they got, so the Flee role of the NPC loop reacts to it. The dead are not, and an
/// event of an earlier day (a catch-up) frightens nobody now: `hz::strike` gives no `Threat` for it
/// and marks its wounds not `fresh`. Who loses a home without having an address yet (they came from
/// another site, `Handler::Travel`) gets one first, so the loss is recorded and they are rehoused as
/// everybody else; a loss that cannot be recorded is a gap and no `Displaced` event. A home that is
/// on record as lost already (its people fled from it before it fell) is not lost again: the person lives
/// elsewhere by now, and the first record stands. The loss of a next home before the place graph is rebuilt moves
/// `ext.home` on to it, so `ext.home` names the last home lost until the rebuild (`home_on`,
/// `action::shelter_of`). The address of a home that fell or burnt (`address_of_home`: not always the present one)
/// gets a row in `wide.damage`, so `homes::plan` puts nobody there again; a home that was only
/// fled may still stand and gets none. Goods and things are lost by cause (w1 3.28); every damage row opens a
/// repair (`wide::repair`). News go through `wide::tell`.
pub fn apply_world_effects(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    fx: &[WorldEffect],
) -> Vec<SimEvent> {
    let lived = was_lived(st, site, at);
    apply_world_effects_as(st, or, site, day, at, fx, lived)
}

/// `apply_world_effects` for a caller that knows whether the people of the site were stepped through `at` (`lived`).
pub(crate) fn apply_world_effects_as(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    fx: &[WorldEffect],
    lived: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut deaths: Vec<(PersonId, String)> = Vec::new();
    let mut lost: BTreeMap<PersonId, Address> = BTreeMap::new();
    let mut fled: BTreeSet<PersonId> = BTreeSet::new();
    let unaddressed: BTreeSet<PersonId> = fx
        .iter()
        .filter_map(|e| {
            if let WorldEffect::Displaced { person, .. }
            | WorldEffect::Fled {
                person,
                displaced: Some(_),
                ..
            } = e
            {
                Some(*person)
            } else {
                None
            }
        })
        .filter(|pid| {
            st.people
                .get(*pid)
                .is_some_and(|p| p.core.alive && p.ext.address.is_none())
        })
        .collect();
    if !unaddressed.is_empty() {
        out.extend(crate::homes::assign_new(st, &unaddressed));
    }
    let spots = if fx
        .iter()
        .any(|e| matches!(e, WorldEffect::PlaceDamaged { .. }))
    {
        site_places(st, or.place_graph(site), site, at)
    } else {
        Vec::new()
    };
    let mut fear: BTreeMap<PersonId, f64> = BTreeMap::new();
    let mut scare = |who: PersonId, x: f64| {
        let f = fear.entry(who).or_insert(0.0);
        *f = f.max(x);
    };
    for e in fx {
        match e {
            WorldEffect::Gap { from, to } => {
                out.extend(st.gap("sim.hazards.catch_up", format!("{site:?}:{from}..{to}")))
            }
            // [NEW] An event that lasts is reported once per site, not at every pass it is still
            // going on (a wildfire used to fill the log with ~30 identical rows a day).
            WorldEffect::Event { event } => {
                let fresh = st
                    .sites
                    .get_mut(site)
                    .is_none_or(|s| s.note_hazard_event(&event.id));
                if fresh {
                    out.push(SimEvent::Hazard {
                        site,
                        kind: "event".to_string(),
                        detail: event.id.clone(),
                    });
                }
            }
            WorldEffect::Aftershocks { sequence, count } => out.push(SimEvent::Hazard {
                site,
                kind: "aftershocks".to_string(),
                detail: format!("{sequence}:{count}"),
            }),
            WorldEffect::PlaceDamaged {
                event,
                place,
                damage,
            } => {
                out.push(SimEvent::Hazard {
                    site,
                    kind: "place_damaged".to_string(),
                    detail: format!("{event}:{place:?}:{}", damage.level),
                });
                open_repair(st, or, site, at, &spots, *place, damage);
                out.extend(things_hit(st, or, site, *place, damage, at));
            }
            // Ground that burns has a damage row too: its things are met there.
            WorldEffect::PlaceBurning { event, place, .. } => out.push(SimEvent::Hazard {
                site,
                kind: "place_burning".to_string(),
                detail: format!("{event}:{place:?}"),
            }),
            // The event itself is told already; the plots read this (`WorldState.ground_struck`).
            WorldEffect::GroundStruck {
                place, start, harm, ..
            } => {
                if let Some(at) = st
                    .sites
                    .get(site)
                    .map(|s| s.clock(st.epoch).ledger_instant(*start))
                {
                    st.ground_struck.push(crate::state::GroundStrike {
                        place: *place,
                        at,
                        harm: *harm,
                        share: 1.0,
                    });
                }
            }
            WorldEffect::Wound {
                person,
                wound,
                fresh,
                ..
            } => {
                if let Some(x) =
                    wound_at(st, or, *person, wound, at, lived, &mut out).filter(|_| *fresh)
                {
                    scare(*person, x);
                }
            }
            WorldEffect::Threat {
                person, lethality, ..
            } => scare(*person, 100.0 * lethality),
            WorldEffect::Death { person, cause, .. } => deaths.push((*person, death_code(*cause))),
            // He ran from a burning place that is not his home: he still has one.
            WorldEffect::Fled {
                event,
                person,
                displaced: None,
            } => out.push(SimEvent::Hazard {
                site,
                kind: "fled".to_string(),
                detail: format!("{event}:{person:?}"),
            }),
            WorldEffect::Displaced {
                person, displaced, ..
            }
            | WorldEffect::Fled {
                person,
                displaced: Some(displaced),
                ..
            } => {
                let cause = cause_code(displaced.cause).to_string();
                let known = st
                    .people
                    .get(*person)
                    .and_then(|p| p.ext.displaced.as_ref())
                    .filter(|d| d.home.is_some() && d.home == displaced.home)
                    .map(|d| d.from);
                let first = known.is_none();
                let Some(from) = known.or_else(|| {
                    st.people
                        .get(*person)
                        .and_then(|p| address_of_home(or, st.seed, p, displaced.home))
                }) else {
                    out.extend(st.gap("sim.hazards.displaced", format!("{person:?}:no address")));
                    continue;
                };
                let fell = matches!(e, WorldEffect::Displaced { .. });
                if fell {
                    out.extend(home_ruined(st, site, day, at, displaced, &from));
                }
                if first {
                    if let Some(p) = st.people.get_mut(*person) {
                        p.ext.displaced = Some(wide::Displaced {
                            day,
                            cause: cause.clone(),
                            from,
                            home: displaced.home,
                            at,
                        });
                        p.ext.home = displaced.home.or(p.ext.home);
                    }
                    lost.insert(*person, from);
                    out.push(SimEvent::Displaced {
                        who: *person,
                        cause,
                    });
                }
                // An ember fire drives him out and then takes the home, in one pass.
                if fell && (first || fled.contains(person)) {
                    out.extend(home_goods_lost(st, or, *person, displaced.cause, at));
                } else if !fell && first {
                    fled.insert(*person);
                }
            }
            WorldEffect::PriceShock { shock } => out.push(SimEvent::Hazard {
                site,
                kind: "price_shock".to_string(),
                detail: format!("{:?}:{}", shock.good, shock.factor),
            }),
            WorldEffect::PriceShockEnded { good } => out.push(SimEvent::Hazard {
                site,
                kind: "price_shock_ended".to_string(),
                detail: format!("{good:?}"),
            }),
            WorldEffect::Rumour {
                kind,
                strength,
                place,
                day,
                minute,
                wakes,
                ..
            } => {
                let Some(happened) = st
                    .sites
                    .get(site)
                    .map(|s| s.clock(st.epoch).ledger_instant(*minute))
                else {
                    continue;
                };
                let address = place.and_then(|p| {
                    let graph = or.place_graph(site);
                    let around =
                        site_places(st, graph, site, happened.saturating_add(Span::ms(-1)));
                    let (building, own) = building_of(st, graph, &around, site, p);
                    address_at(st, site, building, happened)
                        .or_else(|| own.as_deref().and_then(Address::parse))
                });
                let news = News {
                    kind,
                    day: LocalDay(*day),
                    happened,
                    strength: *strength,
                    address,
                    reach: place.map_or(Reach::Site { wakes: *wakes }, Reach::Place),
                };
                out.extend(wide::tell(st, or, site, &news, at, lived));
            }
        }
    }
    out.extend(apply_deaths(st, or, &deaths, at));
    if lived {
        for e in fx {
            if let WorldEffect::PlaceBurning { place, .. } = e {
                out.extend(out_of_fire(st, or, site, *place, at));
            }
        }
    }
    if !lost.is_empty() {
        out.extend(rehouse(st, or, site, day, at, &lost));
    }
    out.extend(frighten(st, or, at, "local", fear));
    out
}

/// The home at `from` is uninhabitable: its row in `wide.damage` (with the event of it when it is new or worse), and its
/// repair.
fn home_ruined(
    st: &mut WorldState,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    displaced: &hz::Displaced,
    from: &Address,
) -> Option<SimEvent> {
    let s = st.sites.get_mut(site)?;
    // the effect itself says the home is uninhabitable; the ledger knows how badly
    let level = displaced
        .home
        .and_then(|h| hz::damage_of(&s.hazards, h))
        .map_or(hz::DISPLACE_LEVEL, |d| d.level.max(hz::DISPLACE_LEVEL));
    let (key, cause) = (from.to_string(), cause_code(displaced.cause).to_string());
    if s.wide.damage.get(&key).is_some_and(|d| d.level >= level) {
        return None;
    }
    s.wide.damage.insert(
        key.clone(),
        wide::Damage {
            level,
            day,
            cause: cause.clone(),
            at,
        },
    );
    if let Some(h) = displaced.home {
        let work = wide::REPAIR_WORK[usize::from(level.min(4))];
        let r = s.wide.repair.entry(h).or_insert(wide::Repair {
            day,
            left: work,
            places: BTreeSet::new(),
            address: None,
            opened: None,
        });
        r.address = Some(key.clone());
        // a room fell and not the entry: the home is lost all the same
        r.left = r.left.max(work);
        r.opened = None;
    }
    Some(SimEvent::HomeDamaged {
        site,
        address: key,
        level,
        cause,
    })
}

/// Share of the hazard of a cataclysm node a person meets under a roof \[NEW\] \[unverified\], on the channels a roof
/// stops (`is_roofed`; p5 8.6 shelter: a common house shelters less than `Shelter::reinforced`).
pub const HOME_SHELTER: f64 = 0.7;

/// Strikes: they go through the ledger of the site (`planet_events`) and harm by its damage and its wounds.
fn is_strike(c: HazardChannel) -> bool {
    use HazardChannel as C;
    matches!(c, C::Shaking | C::Wave | C::Ash | C::Blast)
}

/// What a roof keeps off. Hunger, sickness, the cold of a famine year and flight are not among it.
fn is_roofed(c: HazardChannel) -> bool {
    use HazardChannel as C;
    matches!(
        c,
        C::Shaking | C::Blast | C::Ash | C::Radiation | C::Uv | C::Debris
    )
}

/// What the cataclysm schedule does at a site over one window, from one scan
/// (`CataclysmWorld::day_at`): the exposure over the window and every node acting at the site at any
/// time of it, including those that need not kill (ash fall, crop failure, light shaking) and those
/// shorter than the window (requests/we-sim.md 21, 25).
struct CataclysmScan {
    exposure: Vec<Exposure>,
    acting: BTreeMap<String, ActiveNode>,
}

impl CataclysmScan {
    /// The window `[from, to]` in open air at a point with the coast and the height of `site`. Cataclysm time is Julian
    /// years since the world epoch (C4, `cataclysm::years_of`); nothing is asked about the time before it.
    fn over(
        cw: &CataclysmWorld,
        epoch: &Epoch,
        (lat, lon): (f64, f64),
        from: Instant,
        to: Instant,
        site: QuerySite,
    ) -> Result<CataclysmScan, QueryError> {
        let (t0, t1) = (years_of(epoch, from).max(0.0), years_of(epoch, to));
        let x = cw.day_at(lat, lon, t0, t1, Detail::Near, &Shelter::default(), site)?;
        Ok(CataclysmScan {
            exposure: x.exposure,
            acting: x.acting.into_iter().map(|a| (a.node.clone(), a)).collect(),
        })
    }
    /// The nodes that act without killing; no strikes.
    fn quiet(&self) -> impl Iterator<Item = &ActiveNode> {
        self.acting.values().filter(move |a| {
            !is_strike(a.channel) && !self.exposure.iter().any(|x| x.node == a.node)
        })
    }
    /// Every node that can kill, with a usable hazard.
    fn deadly(&self) -> impl Iterator<Item = &Exposure> {
        self.exposure
            .iter()
            .filter(|x| x.integrated_hazard.is_finite() && x.integrated_hazard >= 0.0)
    }
    /// Those of them that strike nothing.
    fn lethal(&self) -> impl Iterator<Item = &Exposure> {
        self.deadly().filter(|x| !is_strike(x.channel))
    }
    /// The nodes the roll of the window is about: a sickness kills by its course in the body (`infections`).
    fn rolled(&self) -> impl Iterator<Item = &Exposure> {
        self.lethal()
            .filter(|x| x.channel != HazardChannel::Disease)
    }
    /// The integrated hazard of the rolled nodes by channel and the death cause it stands for, the node kind with the
    /// largest share of it. None = nothing can kill.
    fn toll(&self) -> Option<(Vec<(HazardChannel, f64)>, String)> {
        let mut parts = Vec::new();
        let mut by_kind: BTreeMap<String, f64> = BTreeMap::new();
        for x in self.rolled() {
            parts.push((x.channel, x.integrated_hazard));
            *by_kind.entry(cataclysm_cause(x.kind)).or_insert(0.0) += x.integrated_hazard;
        }
        let (cause, _) = by_kind
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))?;
        (parts.iter().map(|(_, h)| h).sum::<f64>() > 0.0).then_some((parts, cause))
    }
    fn has(&self, node: &str) -> bool {
        self.acting.contains_key(node) || self.exposure.iter().any(|x| x.node == node)
    }
    /// The nodes that strike nothing, the quiet ones first: node, kind, channel, arrival.
    fn nodes(&self) -> Vec<(String, NodeKind, HazardChannel, f64)> {
        let quiet = self
            .quiet()
            .map(|a| (a.node.clone(), a.kind, a.channel, a.start));
        quiet
            .chain(
                self.lethal()
                    .map(|x| (x.node.clone(), x.kind, x.channel, x.start)),
            )
            .collect()
    }
}

/// The cause of a death by a node, as the event log names it.
fn cataclysm_cause(kind: NodeKind) -> String {
    format!("{CATACLYSM}{kind:?}").to_lowercase()
}

const CATACLYSM: &str = "cataclysm:";

/// Whether a cause of death is a cataclysm.
pub(crate) fn is_of_cataclysm(cause: &str) -> bool {
    cause.starts_with(CATACLYSM)
}

/// \[NEW\] Notes what the window that ends at `to` takes of the counted people of the site: the hazard of every
/// deadly node, strikes and sicknesses included, behind the roof of a home where a roof helps.
fn note_losses(st: &mut WorldState, site: SiteId, scan: &CataclysmScan, to: Instant) {
    let t = years_of(&st.epoch, to);
    let Some(s) = st.sites.get_mut(site) else {
        return;
    };
    for x in scan.deadly().filter(|x| x.integrated_hazard > 0.0) {
        let l = s.losses.entry(x.node.clone()).or_insert(NodeLoss {
            start: x.start.max(0.0),
            toll: 0.0,
        });
        l.toll += x.integrated_hazard
            * if is_roofed(x.channel) {
                HOME_SHELTER
            } else {
                1.0
            };
    }
    // All at once and only when nothing is missing any more: a dropped row would change what the others say.
    if !s.losses.is_empty() && s.lost_ln(t) == 0.0 && !s.losses.keys().any(|n| scan.has(n)) {
        s.losses.clear();
    }
}

/// The row of a cataclysm node that is new at a site.
fn onset_row(site: SiteId, node: &str, kind: NodeKind, channel: HazardChannel) -> SimEvent {
    SimEvent::Hazard {
        site,
        kind: "cataclysm".to_string(),
        detail: format!("{node}:{kind:?}:{channel:?}").to_lowercase(),
    }
}

/// Food shock: the strongest food-channel node of `acting` sets the grain price factor of the site.
/// The row of a change of the factor, if there is one.
fn set_cataclysm_price<'a>(
    st: &mut WorldState,
    site: SiteId,
    acting: impl Iterator<Item = &'a ActiveNode>,
) -> Option<SimEvent> {
    let food = acting
        .filter(|a| is_food_channel(a.channel))
        .map(|a| a.level)
        .filter(|l| l.is_finite() && *l > 0.0)
        .fold(0.0f64, f64::max);
    let factor = cataclysm_grain_factor(food);
    let s = st.sites.get_mut(site)?;
    if (factor - s.cataclysm_price).abs() <= 1e-9 {
        return None;
    }
    s.cataclysm_price = factor;
    let (kind, detail) = if factor > 1.0 {
        ("cataclysm_price", format!("grain:{factor:.3}"))
    } else {
        ("cataclysm_price_ended", "grain".to_string())
    };
    Some(SimEvent::Hazard {
        site,
        kind: kind.to_string(),
        detail,
    })
}

/// \[NEW\] The share of the `window` a resident was in an indoor place of the site (DECISIONS 65), 0..=1; the rest is
/// outdoors, on the road, between two sites or in an unknown place. The window is that of a day people were
/// stepped through; None = nobody moved them, they were at home all the time. The second value: he was in no known
/// place for a part of it.
fn shelter_over(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    places: &[SitePlace],
    pid: PersonId,
    by: Instant,
    window: Option<(Instant, Instant)>,
) -> (f64, bool) {
    let stand = |when: Option<Instant>| match stand_of(st, graph, places, pid, by, when) {
        Stand::In(spot) => (spot.indoor, false),
        Stand::Road | Stand::Away => (false, false),
        Stand::Unknown => (false, true),
    };
    let Some((from, to)) = window else {
        let (indoor, unknown) = stand(None);
        return (if indoor { 1.0 } else { 0.0 }, unknown);
    };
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

/// The part of the hazard of a channel that reaches who spends the share `indoor` of the time under a roof.
fn reaching(c: HazardChannel, indoor: f64) -> f64 {
    if is_roofed(c) {
        1.0 - indoor * (1.0 - HOME_SHELTER)
    } else {
        1.0
    }
}

/// The part of the hazards `xs` a person meets who spent the share `indoor` of the time under a roof.
fn met(xs: &[(HazardChannel, f64)], indoor: f64) -> f64 {
    xs.iter().map(|(c, h)| h * reaching(*c, indoor)).sum()
}

/// Chance to die of an integrated hazard.
fn p_death(hazard: f64) -> f64 {
    1.0 - we_core::math::exp(-hazard)
}

/// One roll of a window for one person.
struct Rolled {
    pid: PersonId,
    /// Share of the window under a roof.
    indoor: f64,
    u: f64,
    dies: bool,
}

/// One roll of `roll`, keyed by the person, for each living resident against the hazards `total` as far as they reach
/// him over the `window` (`shelter_over`). Who is held by a scene is rolled too: no scene settles these nodes, and his
/// trail tells where he was. The second value: who was in no known place (`no_place_gaps`), so no roof is assumed.
fn roll_cataclysm(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    site: SiteId,
    by: Instant,
    window: Option<(Instant, Instant)>,
    total: &[(HazardChannel, f64)],
    roll: Stream,
) -> (Vec<Rolled>, BTreeSet<PersonId>) {
    let places = site_places(st, graph, site, by);
    let mut unplaced = BTreeSet::new();
    let mut rolls = Vec::new();
    for (pid, p) in st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.is_at(site))
    {
        let (indoor, unknown) = shelter_over(st, graph, &places, pid, by, window);
        if unknown && p.scene_held.is_none() {
            unplaced.insert(pid);
        }
        let u = roll.unit(pid);
        rolls.push(Rolled {
            pid,
            indoor,
            u,
            dies: u < p_death(met(total, indoor)),
        });
    }
    (rolls, unplaced)
}

/// \[NEW\] When somebody whose roll is `u` dies of the hazards `rows` (integrated hazard that reaches him, from, to; Julian
/// years), each spread evenly over its overlap with the window: the first moment at which the hazard gathered reaches
/// -ln(1 - u). The roll that decides the death also dates it: no new dice.
fn death_time(rows: &[(f64, f64, f64)], u: f64) -> Option<f64> {
    let need = -we_core::math::ln_1p(-u);
    let mut cuts: Vec<f64> = rows.iter().flat_map(|r| [r.1, r.2]).collect();
    cuts.sort_by(f64::total_cmp);
    cuts.dedup();
    let mut have = 0.0;
    for w in cuts.windows(2) {
        let rate: f64 = rows
            .iter()
            .filter(|r| r.1 <= w[0] && r.2 >= w[1])
            .map(|r| r.0 / (r.2 - r.1))
            .sum();
        let add = rate * (w[1] - w[0]);
        if have + add >= need && rate > 0.0 {
            return Some(w[0] + (need - have) / rate);
        }
        have += add;
    }
    // the last bit of rounding
    cuts.last().copied()
}

/// News of a node that is new at a site: everybody there sees it come, over days.
#[allow(clippy::too_many_arguments)]
fn cataclysm_news(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    kind: NodeKind,
    start: Instant,
    at: Instant,
    lived: bool,
) -> Vec<SimEvent> {
    let Some(day) = st
        .sites
        .get(site)
        .map(|s| s.clock(st.epoch).local(start).day)
    else {
        return Vec::new();
    };
    wide::tell(
        st,
        or,
        site,
        &News {
            kind: kind.name(),
            day,
            happened: start,
            strength: None,
            address: None,
            reach: Reach::Slow,
        },
        at,
        lived,
    )
}

/// Rumours of a sickness that is on its way and, in a skip (`tremors`), the tremors before an eruption, whose signs begin
/// in `(from, to]`: each with the instant it begins. The day tells the tremors from the ledger (`volcano_signs`) under
/// the same key.
fn sign_news(
    st: &mut WorldState,
    or: &WorldOracles,
    cw: &CataclysmWorld,
    site: SiteId,
    (from, to): (Instant, Instant),
    tremors: bool,
    lived: bool,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let (lat, lon, clock, epoch) = (s.lat, s.lon, s.clock(st.epoch), st.epoch);
    let (t0, t1) = (years_of(&epoch, from).max(0.0), years_of(&epoch, to));
    if t1 < t0 {
        return out;
    }
    let sickness = [Kind::Pandemic, Kind::EngineeredEpidemic]
        .map(|k| (k, Sign::RumorsOfSickness, "sickness_rumour", Reach::Hearsay));
    let ground = tremors.then_some((
        Kind::Volcano,
        Sign::GroundTremor,
        "volcano_signs",
        Reach::Site { wakes: false },
    ));
    for (kind, sign, word, reach) in sickness.into_iter().chain(ground) {
        let coming = match cw.coming(lat, lon, t0, t1, kind, sign) {
            Ok(x) => x,
            Err(e) => {
                out.extend(
                    st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}"))
                        .map(|e| (to, e)),
                );
                continue;
            }
        };
        for c in coming {
            let Some(shows) =
                instant_of(&epoch, c.t - c.lead_years).filter(|t| *t > from && *t <= to)
            else {
                continue;
            };
            let dated = if kind == Kind::Volcano {
                instant_of(&epoch, c.t)
            } else {
                Some(shows)
            };
            let Some(day) = dated.map(|t| clock.local(t).day) else {
                continue;
            };
            let news = News {
                kind: word,
                day,
                happened: shows,
                strength: None,
                address: None,
                reach,
            };
            out.extend(
                wide::tell(st, or, site, &news, shows, lived)
                    .into_iter()
                    .map(|e| (shows, e)),
            );
        }
    }
    out
}

/// What a sickness of the schedule does to one person, at its instant.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Infection {
    /// He falls ill; `severe`: he belongs to those the node kills.
    Ill { severe: bool },
    /// He has no body for the illness: the node kills him.
    Dies(NodeKind),
}

/// Days from the infection to the death of somebody without a body \[unverified\].
const BODILESS_COURSE_DAYS: i64 = 14;

/// \[NEW\] Who falls ill of the sicknesses of the schedule in `(from, to]`, in time order. The value of a Disease node is
/// the share of the people it reaches (its attack), its death the share it kills. Whom it reaches and when depends on
/// the node and the person alone (`u < attack`, at the moment the share reached is `u`), so a stretch cut anywhere gives
/// each the same infection. Of those with a body so many fall ill severely that the deaths of the severe course
/// (`IllnessSpec::death_severe`) are the deaths of the node; when it kills more than that every case is severe.
fn infections(
    st: &mut WorldState,
    or: &WorldOracles,
    cw: &CataclysmWorld,
    site: SiteId,
    hsite: &hz::Site,
    (from, to): (Instant, Instant),
) -> (Vec<(Instant, PersonId, Infection)>, Vec<SimEvent>) {
    let (mut out, mut gaps) = (Vec::new(), Vec::new());
    let Some((lat, lon)) = st.sites.get(site).map(|s| (s.lat, s.lon)) else {
        return (out, gaps);
    };
    let epoch = st.epoch;
    // Who has no body dies of an infection from before the window.
    let back = from.saturating_add(Span::std_days(-(BODILESS_COURSE_DAYS + 1)));
    let (t0, t1) = (years_of(&epoch, back).max(0.0), years_of(&epoch, to));
    if t1 < t0 {
        return (out, gaps);
    }
    let nodes = match cw.nodes_at(lat, lon, t0, t1, hsite.query_site()) {
        Ok(x) => x,
        Err(e) => {
            gaps.extend(st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}")));
            return (out, gaps);
        }
    };
    let within = |t: &Instant| *t > from && *t <= to;
    for n in nodes
        .iter()
        .filter(|n| n.channel == HazardChannel::Disease && n.value > 0.0)
    {
        let Some(death_severe) = or
            .body
            .illnesses
            .get(&IllnessId::named(PANDEMIC))
            .map(|s| s.death_severe)
            .filter(|d| *d > 0.0)
        else {
            gaps.extend(st.gap("sim.hazards.no_illness", PANDEMIC));
            break;
        };
        let s = crate::det::stream(st.seed, crate::det::D_WIDE)
            .sub("infection")
            .sub(n.node.as_str());
        let attack = n.value.clamp(0.0, 1.0 - 1e-12);
        let deaths_per_ill = (n.death / attack).min(1.0);
        for pid in st.residents(site) {
            let u = s.unit(pid);
            if u >= attack {
                continue;
            }
            let share = we_core::math::ln_1p(-u) / we_core::math::ln_1p(-attack);
            let Some(t) = instant_of(&epoch, n.start + (n.end - n.start) * share) else {
                continue;
            };
            let Some(p) = st
                .people
                .get(pid)
                .filter(|p| p.core.born <= t && p.core.dies > t)
            else {
                continue;
            };
            if p.body.is_some() {
                out.extend(Some(t).filter(within).map(|t| {
                    (
                        t,
                        pid,
                        Infection::Ill {
                            severe: s.sub("severe").unit(pid) < deaths_per_ill / death_severe,
                        },
                    )
                }));
            } else if s.sub("bodiless").unit(pid) < deaths_per_ill {
                let end = t.saturating_add(Span::std_days(BODILESS_COURSE_DAYS));
                out.extend(
                    Some(end)
                        .filter(|e| within(e) && p.core.dies > *e)
                        .map(|e| (e, pid, Infection::Dies(n.kind))),
                );
            }
        }
    }
    out.sort_by_key(|(t, pid, _)| (*t, *pid));
    (out, gaps)
}

/// The illness of a pandemic node in the table of the bodies.
const PANDEMIC: &str = "pandemic_fever";

/// One infection happens. `illness::give` brings the body to `t` first, a healthy one at rest.
fn infect(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    what: Infection,
    t: Instant,
) -> Vec<(Instant, SimEvent)> {
    match what {
        Infection::Ill { severe } => {
            crate::illness::give(st, or, pid, IllnessId::named(PANDEMIC), Some(severe), t)
                .into_iter()
                .map(|e| (t, e))
                .collect()
        }
        Infection::Dies(kind) => apply_deaths_at(st, or, &[(pid, cataclysm_cause(kind), t)]),
    }
}

/// Steps the cataclysm consequences of one local day at a site (p5 8.6, s10 6.1) \[NEW\]. The strikes of the schedule
/// (shaking, wave, ash, blast) are not among them: they are events of the ledger (`draw_day`). A node new at the site is
/// reported once, as `Hazard { kind: "cataclysm" }`, and told as news; one that acted before the first look is no news.
/// A sickness gives its illness to those it reaches (`infections`). Each living resident dies
/// with one keyed roll against `1 - exp(-H)` of the integrated hazard of the other nodes over the
/// day (H times `HOME_SHELTER` for the part of the day he was in an indoor place of the
/// site, `shelter_over`, on the channels a roof keeps off, `is_roofed`; an unknown place gives no shelter and the gap
/// `NO_PLACE_GAP`). Who is held by a scene counts for the whole day like everybody, by his trail: no scene settles these
/// nodes. The cause is the node kind with the largest integrated hazard; who survives the roll
/// is frightened by the chance of death from the nodes new at the site (`frighten`, spec-mind-perc:F4; in a scene the
/// fear is the scene's): a node that goes on for years
/// frightens at its onset, not again every midnight. A node is new on the local day it arrives and,
/// when it arrives in the second half of that day, on the next day too: whatever the clock time of
/// its start, people meet the fear of at least its first half day, or of all of a shorter node. What the day takes of
/// the counted people is noted (`note_losses`). No
/// schedule = nothing happens (a world without cataclysms is a valid configuration); a failed query
/// is a gap. lived = the people of the site were stepped through the day.
pub(crate) fn cataclysm_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    lived: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(cw) = or.cataclysm.as_ref() else {
        return out;
    };
    if st.sites.get(site).is_none() {
        return out;
    }
    let hsite = match site_facts(st, or, site) {
        Ok(x) => x,
        Err(gap) => {
            out.extend(gap);
            return out;
        }
    };
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let (point, len) = ((s.lat, s.lon), s.local_day.len);
    let mut seen = s.cataclysm_seen.clone();
    let (epoch, day_start) = (st.epoch, at.saturating_add(-len));
    let scan = match CataclysmScan::over(cw, &epoch, point, day_start, at, hsite.query_site()) {
        Ok(x) => x,
        Err(e) => {
            out.extend(st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}")));
            return out;
        }
    };
    let began = years_of(&epoch, day_start);
    for (node, kind, channel, start) in scan.nodes() {
        if seen.insert(node.clone()) && start >= began {
            out.push(onset_row(site, &node, kind, channel));
            let start = instant_of(&epoch, start)
                .unwrap_or(day_start)
                .clamp(day_start, at);
            out.extend(cataclysm_news(st, or, site, kind, start, at, lived));
        }
    }
    out.extend(set_cataclysm_price(st, site, scan.acting.values()));
    // Keep only nodes still acting so the set does not grow without bound.
    seen.retain(|n| scan.has(n));
    if let Some(s) = st.sites.get_mut(site) {
        s.cataclysm_seen = seen;
    }
    let (ill, gaps) = infections(st, or, cw, site, &hsite, (day_start, at));
    out.extend(gaps);
    for (t, pid, what) in ill {
        out.extend(infect(st, or, pid, what, t).into_iter().map(|(_, e)| e));
    }
    note_losses(st, site, &scan, at);
    out.extend(day_toll(st, or, site, day, at, lived, &scan, len));
    out.extend(
        sign_news(st, or, cw, site, (day_start, at), false, lived)
            .into_iter()
            .map(|(_, e)| e),
    );
    out
}

/// The deaths and the fear of a cataclysm day (`cataclysm_day`).
#[allow(clippy::too_many_arguments)]
fn day_toll(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    lived: bool,
    scan: &CataclysmScan,
    len: Span,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    // The nodes that did not act yet at the noon before this day began. The world has no time before its epoch: what
    // acts there arrives with it.
    let noon = years_of(
        &st.epoch,
        at.saturating_add(Span::ms(-(len.as_ms() + len.as_ms() / 2))),
    );
    let onset: Vec<(HazardChannel, f64)> = scan
        .lethal()
        .filter(|x| noon < 0.0 || x.start > noon)
        .map(|x| (x.channel, x.integrated_hazard))
        .collect();
    let toll = scan.toll();
    if toll.is_none() && onset.iter().all(|(_, h)| *h <= 0.0) {
        return out;
    }
    let (total, cause) = toll.unwrap_or_default();
    let day_start = at.saturating_add(-len);
    let roll = crate::det::stream(st.seed, crate::det::D_WIDE)
        .sub("cataclysm")
        .sub(site)
        .sub(day);
    let (rolls, unplaced) = roll_cataclysm(
        st,
        or.place_graph(site),
        site,
        day_start,
        lived.then_some((day_start, at)),
        &total,
        roll,
    );
    let (mut deaths, mut fear) = (Vec::new(), Vec::new());
    for r in rolls {
        let risk = met(&onset, r.indoor);
        if r.dies {
            deaths.push((r.pid, cause.clone()));
        } else if risk > 0.0 && st.people.get(r.pid).is_some_and(|p| p.scene_held.is_none()) {
            fear.push((r.pid, 100.0 * p_death(risk)));
        }
    }
    out.extend(no_place_gaps(st, site, unplaced));
    out.extend(apply_deaths(st, or, &deaths, at));
    out.extend(frighten(st, or, at, "cataclysm", fear));
    out
}

/// \[NEW\] (ARCHITECTURE.md 7.2, goldens:G6) The planetary tier of a site nobody simulates day by day: the
/// cataclysm consequences of `(from, to]`, by the rules of `cataclysm_day` over a whole window instead of
/// a day. Meant for one standard year per call; a longer window is settled year by year of the timeline,
/// so cutting it at a year boundary changes nothing. The windows of a site must follow each other without
/// overlap, those of `cataclysm_day` included: each brings the hazard of all its time.
///
/// Per year (or part of one) there is one scan of the schedule. The strikes of the window and the infections of its
/// sicknesses come first, each at its own instant and by the same events, dice and keys as on days settled one by
/// one: the strikes go through the ledger of the site. Who is hurt or ill lives his days between them. A node new at
/// the site is reported and told once, at the instant it arrives there; one that acted before the window is no news.
/// The food shock sets the grain price factor to its value at the end of the window, and only the nodes
/// still acting then stay in `cataclysm_seen`: the next window neither reports them again nor loses them. Each living
/// resident dies with one roll against `1 - exp(-H)` (sheltered as in
/// `cataclysm_day`: nobody moves the people of such a site, so they are at home), keyed by the site, the
/// window (its first minute, so two parts of one year never share a draw) and the person, at the instant that roll gives
/// (`death_time`). Who dies of
/// age by the end of the window is left to `life::settle_deaths`. Nobody is frightened: the events are long past when
/// anybody can act again. The rows come in ascending time order.
pub(crate) fn cataclysm_span(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    from: Instant,
    to: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    let Some(cw) = or.cataclysm.as_ref() else {
        return out;
    };
    let mut start = from;
    while start < to {
        let year_end = Instant::at_minute((start.year() + 1).saturating_mul(MINUTES_PER_YEAR));
        let end = year_end.min(to);
        out.extend(cataclysm_window(st, or, cw, site, start, end));
        start = end;
    }
    out
}

/// What happens in a window of `cataclysm_span` at an instant of its own.
enum Happening {
    Strike(hz::HazardEvent),
    Infection(PersonId, Infection),
}

/// A strike of the planet schedule in a skip: the hurt have lived their days up to it, the others rested.
fn strike_in_skip(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    hsite: &hz::Site,
    ev: &hz::HazardEvent,
    t: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out = crate::daily::settle_unwell(st, or, site, t);
    crate::daily::rest_bodies(st, site, t, |p| !crate::daily::lives_day(p, or));
    let Some((lat, lon, clock)) = st
        .sites
        .get(site)
        .map(|s| (s.lat, s.lon, s.clock(st.epoch)))
    else {
        return out;
    };
    // Only an eruption asks for the weather, for the rain on its ash. An oracle that does not know it leaves a gap.
    let src = or.weather.as_ref().map(|wx| OracleDays {
        wx: wx.as_ref(),
        lat,
        lon,
        clock,
        feeds: hsite.river.map(|r| (r.lat, r.lon)),
        missing: core::cell::RefCell::new(Vec::new()),
    });
    let asks = matches!(ev.data, hz::HazardKind::Eruption { .. });
    let weather: &dyn hz::WeatherSource = match src.as_ref().filter(|_| asks) {
        Some(s) => s,
        None => &NoWeather,
    };
    let (gaps, fx) = settle_site(
        st,
        or,
        site,
        t,
        false,
        hsite,
        weather,
        Vec::new(),
        Crowd::Residents,
        &|ledger, ctx, stands| {
            let ev = hz::in_weather(ev, &ctx.weather.hours(ev.day), ctx.site.g_m_s2);
            hz::settle_events(ledger, ctx, vec![ev], stands)
        },
    );
    out.extend(gaps.into_iter().map(|e| (t, e)));
    if asks && src.is_none() {
        out.extend(
            st.gap("sim.hazards.no_weather", format!("{site:?}"))
                .map(|e| (t, e)),
        );
    }
    for (code, d) in src.map(|s| s.missing.take()).unwrap_or_default() {
        out.extend(st.gap(code, format!("{site:?}:d{d}")).map(|e| (t, e)));
    }
    stop_clocks(st, &fx, t, false);
    out.extend(
        apply_world_effects_as(st, or, site, LocalDay(ev.day), t, &fx, false)
            .into_iter()
            .map(|e| (t, e)),
    );
    out
}

/// One window of `cataclysm_span`.
fn cataclysm_window(
    st: &mut WorldState,
    or: &WorldOracles,
    cw: &CataclysmWorld,
    site: SiteId,
    from: Instant,
    to: Instant,
) -> Vec<(Instant, SimEvent)> {
    let mut out: Vec<(Instant, SimEvent)> = Vec::new();
    if st.sites.get(site).is_none() {
        return out;
    }
    let hsite = match site_facts(st, or, site) {
        Ok(x) => x,
        Err(gap) => {
            out.extend(gap.map(|e| (to, e)));
            return out;
        }
    };
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let (epoch, query) = (st.epoch, hsite.query_site());
    let (lat, lon, clock, day_min) = (s.lat, s.lon, s.clock(epoch), i64::from(s.day_min()));
    let mut seen = s.cataclysm_seen.clone();
    let (t0, t1) = (years_of(&epoch, from).max(0.0), years_of(&epoch, to));
    // The scan gives the highest level of a node in the window; what acts at its end, and how
    // strongly, is a question about that one instant.
    let asked = CataclysmScan::over(cw, &epoch, (lat, lon), from, to, query).and_then(|scan| {
        Ok((
            scan,
            cw.acting(lat, lon, t1, t1, Detail::Near, Some(query))?,
            planet_events(st, cw, site, &hsite, from, to)?,
        ))
    });
    let (scan, last, strikes) = match asked {
        Ok(x) => x,
        Err(e) => {
            out.extend(
                st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}"))
                    .map(|e| (to, e)),
            );
            return out;
        }
    };
    let (ill, gaps) = infections(st, or, cw, site, &hsite, (from, to));
    out.extend(gaps.into_iter().map(|e| (to, e)));
    let mut happenings: Vec<(Instant, Happening)> = strikes
        .into_iter()
        .map(|(t, ev)| (t, Happening::Strike(ev)))
        .collect();
    happenings.extend(
        ill.into_iter()
            .map(|(t, pid, what)| (t, Happening::Infection(pid, what))),
    );
    happenings.sort_by_key(|(t, _)| *t);
    for (t, h) in happenings {
        out.extend(match h {
            Happening::Strike(ev) => strike_in_skip(st, or, site, &hsite, &ev, t),
            Happening::Infection(pid, what) => infect(st, or, pid, what, t),
        });
    }
    let end = clock.ledger_minute(to);
    let closed = st
        .sites
        .get_mut(site)
        .map(|s| hz::close_window(&mut s.hazards, end))
        .unwrap_or_default();
    out.extend(
        apply_world_effects_as(
            st,
            or,
            site,
            LocalDay(end.div_euclid(day_min)),
            to,
            &closed,
            false,
        )
        .into_iter()
        .map(|e| (to, e)),
    );
    for (node, kind, channel, start) in scan.nodes() {
        if seen.insert(node.clone()) && start >= t0 {
            let arrival = instant_of(&epoch, start).unwrap_or(from).clamp(from, to);
            out.push((arrival, onset_row(site, &node, kind, channel)));
            out.extend(
                cataclysm_news(st, or, site, kind, arrival, arrival, false)
                    .into_iter()
                    .map(|e| (arrival, e)),
            );
        }
    }
    out.extend(sign_news(st, or, cw, site, (from, to), true, false));
    out.extend(set_cataclysm_price(st, site, last.iter()).map(|e| (to, e)));
    seen.retain(|n| last.iter().any(|a| a.node == *n));
    if let Some(s) = st.sites.get_mut(site) {
        s.cataclysm_seen = seen;
    }
    note_losses(st, site, &scan, to);
    if let Some((total, cause)) = scan.toll() {
        // The local day that ends at `to` or is under way then: the homes it began with shelter the people.
        let last_day = clock.day_start(clock.local(to.saturating_add(Span::ms(-1))).day);
        let roll = crate::det::stream(st.seed, crate::det::D_WIDE)
            .sub("cataclysm_span")
            .sub(site)
            .sub(from.minute().0);
        let (rolls, unplaced) =
            roll_cataclysm(st, or.place_graph(site), site, last_day, None, &total, roll);
        out.extend(
            no_place_gaps(st, site, unplaced)
                .into_iter()
                .map(|e| (to, e)),
        );
        let parts: Vec<(HazardChannel, f64, f64, f64)> = scan
            .rolled()
            .filter(|x| x.integrated_hazard > 0.0)
            .map(|x| {
                (
                    x.channel,
                    x.integrated_hazard,
                    x.start.max(t0),
                    x.end.min(t1),
                )
            })
            .filter(|r| r.3 > r.2)
            .collect();
        let mut deaths: Vec<(PersonId, String, Instant)> = Vec::new();
        for r in rolls
            .into_iter()
            .filter(|r| r.dies && st.people.get(r.pid).is_some_and(|p| p.core.dies > to))
        {
            let rows: Vec<(f64, f64, f64)> = parts
                .iter()
                .map(|(c, h, a, b)| (h * reaching(*c, r.indoor), *a, *b))
                .collect();
            let t = death_time(&rows, r.u)
                .and_then(|t| instant_of(&epoch, t))
                .map_or(to, |t| in_window(t, from, to));
            deaths.push((r.pid, cause.clone(), t));
        }
        for (pid, _, t) in &deaths {
            crate::daily::end_clock(st, *pid, *t);
        }
        out.extend(apply_deaths_at(st, or, &deaths));
    }
    out.sort_by_key(|(t, _)| *t);
    out
}

/// `t` on the next whole minute, inside `(from, to]`.
fn in_window(t: Instant, from: Instant, to: Instant) -> Instant {
    let whole = Instant::at_minute(t.minute().0);
    let up = if whole < t {
        whole.saturating_add(Span::minutes(1))
    } else {
        whole
    };
    if up <= from {
        from.saturating_add(Span::ms(1)).min(to)
    } else {
        up.min(to)
    }
}

/// Largest extra grain price share a cataclysm food shock adds \[NEW\] \[unverified\]: x3 at most
/// (historic famine years, e.g. 1816, saw grain prices two to three times normal).
pub const CATACLYSM_GRAIN_MAX: f64 = 2.0;

/// Channels that hit the harvest \[NEW\].
pub fn is_food_channel(c: HazardChannel) -> bool {
    use HazardChannel as C;
    matches!(
        c,
        C::CropFailure | C::Drought | C::Hunger | C::Ash | C::Cooling
    )
}

/// Grain price factor of a food-channel level \[NEW\]: 1 + MAX * (1 - exp(-level)).
pub fn cataclysm_grain_factor(level: f64) -> f64 {
    if !(level.is_finite() && level > 0.0) {
        return 1.0;
    }
    1.0 + CATACLYSM_GRAIN_MAX * (1.0 - we_core::math::exp(-level))
}

/// What the open shocks of a site make of its grain price at `at` (1 = no shock is open): the larger of the
/// local drought and the cataclysm food shock, not their product, because both tell of one harvest. The
/// price people pay is made of it in `prices::grain_price`.
pub fn grain_price_factor(st: &WorldState, site: SiteId, at: Instant) -> f64 {
    let Some(s) = st.sites.get(site) else {
        return 1.0;
    };
    let local = hz::price_factor(&s.hazards, hz::Good::Grain, s.ledger_minute(st.epoch, at));
    [local, s.cataclysm_price]
        .into_iter()
        .filter(|f| f.is_finite())
        .fold(1.0, f64::max)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod rumour_tests;
