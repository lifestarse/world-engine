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
use we_contracts::genesis::TechTier;
use we_contracts::scales::FearState;
use we_contracts::space::{Address, Place, PlaceGraph};
use we_core::id::{derive_id, ActorId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::rng::{Domain, Stream};
use we_core::sched::Lod;
use we_core::time::{
    DayClock, Epoch, Instant, LocalDay, Span, JULIAN_YEAR_SECONDS, MINUTES_PER_YEAR,
};
use we_environ::dwelling::{roof_material, wall_material, DwellingClimate, HousingClass};
use we_hazards::cataclysm::{
    field_at, years_of, ActiveNode, CataclysmWorld, Detail, EventId, Exposure, HazardChannel,
    NodeKind, QueryError, QuerySite, Shelter,
};
use we_hazards::local::{
    self as hz, BuildingClass, HazardHour, MonthClimate, PersonInfo, PlaceInfo, WorldDay,
    WorldEffect,
};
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
/// `ext.home` still is the place of it: `homes::assign` can move people who lost nothing (the household
/// of a head who died), and `ext.home` names the old dwelling until the place graph is rebuilt. The graph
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
    if !p
        .ext
        .displaced
        .as_ref()
        .is_some_and(|d| d.home == Some(home) && d.day < day)
    {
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
pub fn register_home(
    st: &mut WorldState,
    pid: PersonId,
    registered: Option<PlaceId>,
    home: Option<PlaceId>,
    known: impl Fn(PlaceId) -> bool,
) {
    let Some(p) = st.people.get_mut(pid) else {
        return;
    };
    let named = core::mem::replace(&mut p.ext.home, home);
    let Some(home) = home else { return };
    for old in [registered, named]
        .into_iter()
        .flatten()
        .filter(|h| !known(*h))
    {
        st.whereabouts.rehome(ActorId::Person(pid), old, home);
    }
}

/// The homes of a site's living residents on a local day (`home_on`) and whether each is a flat block
/// (w1 3.18.1): the first resident with an address decides, a flat number in it means a flat; a home
/// whose residents have no address has the site's housing (`urban`: flats).
fn flat_homes(st: &WorldState, site: SiteId, day: LocalDay) -> BTreeMap<PlaceId, bool> {
    let mut seen: BTreeMap<PlaceId, Option<bool>> = BTreeMap::new();
    for (_, p) in st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.core.site == site)
    {
        let Some(home) = home_on(st.seed, p, day) else {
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
    st.sites.get(site).is_some_and(|s| s.urban)
}

/// The places of a settlement a hazard can hit, with their buildings: every place of its graph, indoor and
/// outdoor, and the homes of its people (`site_places`). A scene takes a copy when it starts (we-links), so
/// both draw the hits of an event over the same places: these are the places of the site's present local
/// day, which the daily pass settles when it ends. `graph`: the place graph of the site
/// (`WorldOracles::place_graph`); None = nobody gave one, only the homes are known.
pub fn home_places(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    site: SiteId,
    tech: TechTier,
    hsite: &hz::Site,
) -> Vec<PlaceInfo> {
    let Some(s) = st.sites.get(site) else {
        return Vec::new();
    };
    let day = s.clock(st.epoch).local(st.now).day;
    with_buildings(
        st,
        site,
        day,
        tech,
        hsite,
        &site_places(st, graph, site, day),
    )
}

/// The places of a site with the building of each. A place of a home has the building of that home
/// (`flat_homes`), any other place the housing of the site.
fn with_buildings(
    st: &WorldState,
    site: SiteId,
    day: LocalDay,
    tech: TechTier,
    hsite: &hz::Site,
    places: &[SitePlace],
) -> Vec<PlaceInfo> {
    let flats = flat_homes(st, site, day);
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
    hours: u32,
    /// Catch-up days the oracle could not give, each with its gap code (reported after the step).
    missing: core::cell::RefCell<Vec<(&'static str, WorldDay)>>,
}

impl OracleDays<'_> {
    fn month_of(&self, day: WorldDay) -> Option<MonthClimate> {
        self.wx
            .month_climate(self.lat, self.lon, self.clock.day_start(LocalDay(day)))
    }
    /// The hourly rows of a day the stepper can run, or the gap code of what the oracle lacks: a day
    /// without its month climate is as unknown as one without rows, no other day's month stands in.
    fn read(&self, day: WorldDay) -> Result<Vec<HazardHour>, &'static str> {
        let rows = self
            .wx
            .hazard_hours(
                self.lat,
                self.lon,
                self.clock.day_start(LocalDay(day)),
                self.hours,
            )
            .filter(|rows| !rows.is_empty())
            .ok_or("sim.hazards.no_hourly_weather")?;
        self.month_of(day)
            .map(|_| rows)
            .ok_or("sim.hazards.no_month_climate")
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
/// `left`, is no place any more: a ruin its people left before the day (`site_places`).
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

/// The places of a site on the local day `day` (`places_of`): its graph and the homes its living residents
/// have on that day (`home_on`). The graph can still have dwellings that were lost since it was built;
/// one lost before `day` (its people left it, or `wide.damage` has it as a ruin) is not among the places.
pub(crate) fn site_places(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    site: SiteId,
    day: LocalDay,
) -> Vec<SitePlace> {
    let mut homes: BTreeSet<PlaceId> = BTreeSet::new();
    let mut left: BTreeSet<PlaceId> = BTreeSet::new();
    for (_, p) in st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.core.site == site)
    {
        let home = home_on(st.seed, p, day);
        homes.extend(home);
        left.extend(p.ext.home.filter(|h| Some(*h) != home));
    }
    let damage = st.sites.get(site).map(|s| &s.wide.damage);
    let ruin = |a: &Address| {
        damage
            .and_then(|d| d.get(&a.to_string()))
            .is_some_and(|d| d.level >= hz::DISPLACE_LEVEL && d.day < day)
    };
    places_of(graph, &homes, &left, |p| {
        p.address.as_ref().is_some_and(ruin)
    })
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

/// Where a person of the site stands on the day `day`, among its `places` of that day (`site_places`).
/// `when` is the instant asked for on a day the people of the site were stepped through (`was_lived`): the
/// trail of the whereabouts registry tells where he was then (`spot_at`). None = any other day: nobody moved
/// its people and the registry tells of another time, so they are at home (`home_on`), but who is held by a
/// scene is where it has him. Until the place graph is rebuilt the registry can still have a person in a home he
/// lost before the day: he lives in the next one by then. The rebuild puts that one into his trail
/// (`register_home`).
pub(crate) fn stand_of(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    places: &[SitePlace],
    pid: PersonId,
    day: LocalDay,
    when: Option<Instant>,
) -> Stand {
    let Some(p) = st.people.get(pid) else {
        return Stand::Unknown;
    };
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

/// Steps the local hazards of `site` over the local day `day` (the day that just ended at `at`). The pass
/// runs after the day; every event of a day people were stepped through meets each of them where he was
/// when it started (`stand_of`, DECISIONS 65).
pub fn local_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let lived = was_lived(st, site, at);
    local_day_as(st, or, site, day, at, lived)
}

/// `local_day` for a caller that knows whether the people of the site were stepped through the day (`lived`).
pub(crate) fn local_day_as(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    lived: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get(site) else {
        return out;
    };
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
    let Some(hsite) = st.sites.get(site).and_then(|s| s.hazard_site.clone()) else {
        return out;
    };
    let hours = day_min.div_ceil(60).max(1);
    let wd: WorldDay = day.0;
    let src = OracleDays {
        wx: wx.as_ref(),
        lat,
        lon,
        clock,
        hours,
        missing: core::cell::RefCell::new(Vec::new()),
    };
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
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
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
        let (h_m, kg) = p
            .body
            .as_ref()
            .map(|b| (b.profile.cm / 100.0, b.profile.kg))
            .unwrap_or((1.7, 70.0));
        let home = home_on(st.seed, p, day);
        people.push(PersonInfo {
            id: *pid,
            place,
            home,
            height_m: h_m,
            mass_kg: kg,
            alive: p.core.alive,
            in_scene: p.scene_held.is_some(),
        });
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
    let mut ledger = st
        .sites
        .get_mut(site)
        .map(|s| core::mem::take(&mut s.hazards))
        .unwrap_or_default();
    let unplaced = core::cell::RefCell::new(unplaced);
    // Days the stepper did not see (rollups, a site that just became simulated) are caught up day
    // by day by `hz::daily` (w1 3.28: at most `catch_up_days`; beyond that it reports a gap).
    let ctx = hz::SettlementCtx {
        site: &hsite,
        tables: &tables,
        weather: &src,
        day_min: i64::from(day_min),
        settle_km: sim_footprint_km(residents.len()),
        tech,
        places: &places,
        people: &people,
        hearths: NO_HEARTHS,
        dice: &dice,
        params: &params,
    };
    let fx = if lived {
        let day_start = wd * i64::from(day_min);
        hz::daily_at(&mut ledger, &ctx, wd, &|who, minute| {
            // Nobody lived the days before this one that are caught up with it.
            let when = (minute >= day_start)
                .then(|| at.saturating_add(Span::minutes(minute - day_start - i64::from(day_min))));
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
        .filter(|pid| {
            st.people.get(*pid).is_some_and(|p| {
                p.plan.busy_until > now && p.mind.fear.at(now, morale) >= morale.flee_threshold
            })
        })
        .filter(|pid| crate::action::flee_target(st, or, *pid, t).is_some())
        .collect();
    if run.is_empty() {
        return;
    }
    let acting: BTreeSet<PersonId> = crate::agents::actors(st, None).into_iter().collect();
    for pid in run.into_iter().filter(|pid| acting.contains(pid)) {
        let ctx = st.step_ctx(pid, t);
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
        let old = p.plan.busy_until;
        p.plan.busy_until = now;
        p.ext.woke = p.ext.woke.min(now);
        if let Some(b) = p.body.as_mut() {
            b.wake(
                we_body::types::Cause::Forced,
                &ctx,
                &or.body,
                &mut Vec::new(),
            );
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
pub fn apply_world_effects(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    fx: &[WorldEffect],
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut deaths: Vec<(PersonId, String)> = Vec::new();
    let mut moved = false;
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
            }
            WorldEffect::PlaceBurning { event, place, .. } => out.push(SimEvent::Hazard {
                site,
                kind: "place_burning".to_string(),
                detail: format!("{event}:{place:?}"),
            }),
            WorldEffect::Wound {
                person,
                wound,
                fresh,
                ..
            } => {
                let before = st
                    .people
                    .get(*person)
                    .and_then(|p| p.body.as_ref())
                    .map_or(0, |b| b.wounds.len());
                let w = [Effect::Wound {
                    who: ActorId::Person(*person),
                    wound: wound.clone(),
                }];
                match apply_effects(st, or, &w, None, at) {
                    Ok(ev) => out.extend(ev),
                    Err(err) => {
                        out.extend(st.gap("sim.hazards.wound", format!("{person:?}:{err}")))
                    }
                }
                // the body row the wound became (none for a severity-0 wound or a person without a body)
                if let Some(b) = st
                    .people
                    .get(*person)
                    .and_then(|p| p.body.as_ref())
                    .filter(|_| *fresh)
                {
                    if b.wounds.len() > before {
                        if let Some(bw) = b.wounds.last() {
                            scare(
                                *person,
                                we_body::arousal::threat_level(
                                    &we_body::arousal::ThreatKind::Strike(bw),
                                    &b.phys,
                                    b.blood_volume_l(),
                                    &or.body,
                                ),
                            );
                        }
                    }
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
                let cause = format!("{:?}", displaced.cause).to_lowercase();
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
                if matches!(e, WorldEffect::Displaced { .. }) {
                    if let Some(s) = st.sites.get_mut(site) {
                        // the effect itself says the home is uninhabitable; the ledger knows how badly
                        let level = displaced
                            .home
                            .and_then(|h| hz::damage_of(&s.hazards, h))
                            .map_or(hz::DISPLACE_LEVEL, |d| d.level.max(hz::DISPLACE_LEVEL));
                        let key = from.to_string();
                        if s.wide.damage.get(&key).is_none_or(|d| d.level < level) {
                            s.wide.damage.insert(
                                key,
                                crate::wide::Damage {
                                    level,
                                    day,
                                    cause: cause.clone(),
                                },
                            );
                            moved = true;
                        }
                    }
                }
                if first {
                    if let Some(p) = st.people.get_mut(*person) {
                        p.ext.displaced = Some(crate::wide::Displaced {
                            day,
                            cause: cause.clone(),
                            from,
                            home: displaced.home,
                        });
                        p.ext.home = displaced.home.or(p.ext.home);
                    }
                    moved = true;
                    out.push(SimEvent::Displaced {
                        who: *person,
                        cause,
                    });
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
            WorldEffect::Rumour { cause, .. } => {
                let kind = format!("{cause:?}").to_lowercase();
                out.extend(crate::wide::rumor(
                    st,
                    site,
                    &kind,
                    day,
                    RUMOUR_IMPORTANCE,
                    at,
                ));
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
    fn over(
        cw: &CataclysmWorld,
        epoch: &Epoch,
        (lat, lon): (f64, f64),
        from: Instant,
        to: Instant,
    ) -> Result<CataclysmScan, QueryError> {
        let (t0, t1) = (years_of(epoch, from).max(0.0), years_of(epoch, to));
        let x = cw.day_at(lat, lon, t0, t1, Detail::Near, &Shelter::default())?;
        Ok(CataclysmScan {
            exposure: x.exposure,
            acting: x.acting.into_iter().map(|a| (a.node.clone(), a)).collect(),
        })
    }
    /// The nodes that act without killing.
    fn quiet(&self) -> impl Iterator<Item = &ActiveNode> {
        self.acting
            .values()
            .filter(move |a| !self.exposure.iter().any(|x| x.node == a.node))
    }
    /// The nodes that can kill, with a usable hazard.
    fn lethal(&self) -> impl Iterator<Item = &Exposure> {
        self.exposure
            .iter()
            .filter(|x| x.integrated_hazard.is_finite() && x.integrated_hazard >= 0.0)
    }
    /// The integrated hazard of all nodes and the death cause it stands for, the node kind with the
    /// largest share of it. None = nothing can kill.
    fn toll(&self) -> Option<(f64, String)> {
        let mut total = 0.0;
        let mut by_kind: BTreeMap<String, f64> = BTreeMap::new();
        for x in self.lethal() {
            total += x.integrated_hazard;
            *by_kind
                .entry(format!("cataclysm:{:?}", x.kind).to_lowercase())
                .or_insert(0.0) += x.integrated_hazard;
        }
        let (cause, _) = by_kind
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))?;
        (total > 0.0).then_some((total, cause))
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

/// \[NEW\] The share of a cataclysm day's hazard a resident meets (DECISIONS 65): `HOME_SHELTER` for the part of the
/// `window` he was in an indoor place of the site, all of it for the rest (outdoors, on the road, between two
/// sites, in an unknown place). The window is that of a day people were stepped through; None = nobody moved
/// them, they were at home all the time. The second value: he was in no known place for a part of it.
fn shelter_over(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    places: &[SitePlace],
    pid: PersonId,
    day: LocalDay,
    window: Option<(Instant, Instant)>,
) -> (f64, bool) {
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
fn roll_cataclysm(
    st: &WorldState,
    graph: Option<&PlaceGraph>,
    site: SiteId,
    day: LocalDay,
    window: Option<(Instant, Instant)>,
    total: f64,
    roll: Stream,
) -> (Vec<(PersonId, f64, bool)>, BTreeSet<PersonId>) {
    let places = site_places(st, graph, site, day);
    let mut unplaced = BTreeSet::new();
    let mut rolls = Vec::new();
    for (pid, _) in st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.core.site == site && p.scene_held.is_none())
    {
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
pub fn cataclysm_day(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let lived = was_lived(st, site, at);
    cataclysm_day_as(st, or, site, day, at, lived)
}

/// `cataclysm_day` for a caller that knows whether the people of the site were stepped through the day (`lived`).
pub(crate) fn cataclysm_day_as(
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
    let Some(s) = st.sites.get(site) else {
        return out;
    };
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
    let Some((total, cause)) = scan.toll() else {
        return out;
    };
    // The part of `total` from new nodes: those that did not act yet at the noon before this day
    // began. The world has no time before its epoch: what acts there arrives with it.
    let noon = years_of(
        &st.epoch,
        at.saturating_add(Span::minutes(-day_min - day_min / 2)),
    );
    let onset: f64 = scan
        .lethal()
        .filter(|x| noon < 0.0 || x.start > noon)
        .map(|x| x.integrated_hazard)
        .sum();
    let roll = crate::det::stream(st.seed, crate::det::D_WIDE)
        .sub("cataclysm")
        .sub(site)
        .sub(day);
    let mut deaths = Vec::new();
    let mut fear = Vec::new();
    let (rolls, unplaced) = roll_cataclysm(
        st,
        or.place_graph(site),
        site,
        day,
        lived.then_some((day_start, at)),
        total,
        roll,
    );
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
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let (lat, lon) = (s.lat, s.lon);
    // The local day that ends at `to` or is under way then: the homes of that day shelter the people.
    let last_day = s.clock(st.epoch).local(to.saturating_add(Span::ms(-1))).day;
    let mut seen = s.cataclysm_seen.clone();
    let t1 = years_of(&st.epoch, to);
    // The scan gives the highest level of a node in the window; what acts at its end, and how
    // strongly, is a question about that one instant.
    let asked = CataclysmScan::over(cw, &st.epoch, (lat, lon), from, to)
        .and_then(|scan| Ok((scan, cw.acting(lat, lon, t1, t1, Detail::Near, None)?)));
    let (scan, last) = match asked {
        Ok(x) => x,
        Err(e) => {
            out.extend(
                st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}"))
                    .map(|e| (to, e)),
            );
            return out;
        }
    };
    let epoch = st.epoch;
    // An arrival too far back for the timeline lies before the window like any other.
    let stamp = |start: f64| {
        epoch
            .instant_at_seconds(start * JULIAN_YEAR_SECONDS)
            .unwrap_or(from)
            .clamp(from, to)
    };
    for a in scan.quiet() {
        if seen.insert(a.node.clone()) {
            let arrival = arrival_of(cw, &a.node, lat, lon);
            if arrival.is_none() {
                out.extend(
                    st.gap("sim.hazards.cataclysm", format!("{}:no arrival", a.node))
                        .map(|e| (from, e)),
                );
            }
            out.push((
                arrival.map_or(from, stamp),
                onset_row(site, &a.node, a.kind, a.channel),
            ));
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
    let Some((total, cause)) = scan.toll() else {
        return out;
    };
    let roll = crate::det::stream(st.seed, crate::det::D_WIDE)
        .sub("cataclysm_span")
        .sub(site)
        .sub(from.minute().0);
    let (rolls, unplaced) =
        roll_cataclysm(st, or.place_graph(site), site, last_day, None, total, roll);
    out.extend(
        no_place_gaps(st, site, unplaced)
            .into_iter()
            .map(|e| (to, e)),
    );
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
    let n = chain
        .nodes
        .iter()
        .chain(chain.aftershocks.iter())
        .find(|n| n.id == node)?;
    let anywhere = QuerySite {
        coast_km: 0.0,
        elev_m: 0.0,
    };
    let (_, _, delay) = field_at(
        &n.field,
        n.lat,
        n.lon,
        lat,
        lon,
        anywhere,
        cw.planet().radius_km,
        cw.planet().g,
    );
    Some(n.t_start + delay)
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

/// Grain price factor of a site today (1 when there is no open shock): the local hazard shock times
/// the cataclysm food shock. No purchase reads it yet: the household prices of we-mind are shares of
/// the reference income (`person::money::unit_price`), so a shock is stored and logged, but nobody
/// pays more for food (requests/we-sim.md 39).
pub fn grain_price_factor(st: &WorldState, site: SiteId) -> f64 {
    let local = st
        .sites
        .get(site)
        .and_then(|s| s.hazards.prices.get(&hz::Good::Grain))
        .map(|p| p.factor)
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(1.0);
    let cat = st
        .sites
        .get(site)
        .map(|s| s.cataclysm_price)
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(1.0);
    local * cat
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod rumour_tests;
