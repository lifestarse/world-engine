//! Local hazards of a settlement (w1 3.28, s10 2.1-2.6, 6.1) run by the daily pipeline: the
//! we-hazards day stepper over the site's facts from the planet and hourly weather from the
//! [`WeatherOracle`](crate::oracles::WeatherOracle), and every resulting `WorldEffect` applied
//! through the world's single writers (wounds via `apply_effects`, deaths via `life`, displacement
//! and rumour via `wide`). Household fires stay with `wide` (one roll per address), so the stepper
//! is given no hearths. Places come from the place graph of the site (`WorldOracles::place_graph`),
//! people stand where the whereabouts registry has them, and at home on days nobody steps them
//! (`stand_of`, DECISIONS 34). Missing planet, weather or place data is a gap, never a substituted site or
//! sky.
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::life::apply_deaths;
use crate::oracles::{WeatherOracle, WorldOracles};
use crate::state::WorldState;
use std::collections::{BTreeMap, BTreeSet};
use we_checks::{DiceScope, DiceSource};
use we_contracts::effect::Effect;
use we_contracts::space::{Place, PlaceGraph};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::sched::Lod;
use we_core::time::{DayClock, Instant, LocalDay};
use we_hazards::local::{self as hz, HazardHour, MonthClimate, PersonInfo, PlaceInfo, WorldDay, WorldEffect};

/// Settled people per km2 used to size the settlement disc of the stepper \[NEW\] \[unverified\].
pub const SETTLED_PER_KM2: f64 = 3000.0;
/// Smallest settlement radius, km \[NEW\] \[unverified\].
pub const MIN_SETTLE_KM: f64 = 0.3;
/// Importance of an eyewitness hazard rumour (w1 3.28) \[unverified\].
pub const RUMOUR_IMPORTANCE: f64 = 0.7;

/// No hearths for the house-fire roll of `we_hazards::local::daily`: household fires are rolled
/// per address in `wide` (an empty list switches the hazards roll off by its contract).
const NO_HEARTHS: &[we_hazards::local::Hearth] = &[];

/// Radius of a settlement disc from its population (area = pop / density) \[NEW\].
pub fn settle_km(population: u64) -> f64 {
    ((population as f64 / SETTLED_PER_KM2) / core::f64::consts::PI).sqrt().max(MIN_SETTLE_KM)
}

/// Radius of the simulated part of a settlement, km \[NEW\] (integration v2, life:WB-05): the disc
/// whose area is the plots of the `residents` materialised persons at `SETTLED_PER_KM2` (at least
/// one plot). Every hazard outcome of the stepper lands on a place of their graph, so the lightning
/// catch area and the reach of a fire front are those of the simulated places, not of the whole
/// statistical population (which concentrated a town's strike rate on a handful of houses).
pub fn sim_footprint_km(residents: usize) -> f64 {
    ((residents.max(1) as f64 / SETTLED_PER_KM2) / core::f64::consts::PI).sqrt()
}

/// Hazard dice of one site \[NEW\] (integration v2, life:WB-04): the world's hazard scope under
/// the site key, so two sites never draw the same uniforms for the same (day, tag, hour) key.
pub fn site_dice(seed: we_core::id::WorldSeed, site: SiteId) -> DiceSource {
    DiceSource::from_root(we_core::rng::Stream::root(seed).sub(site), DiceScope::Hazard)
}

/// Hourly rows of one local day of a site read through the oracle.
struct OracleDays<'a> {
    wx: &'a dyn WeatherOracle,
    lat: f64,
    lon: f64,
    clock: DayClock,
    hours: u32,
    month: MonthClimate,
    /// Catch-up days the oracle had no hourly rows for (reported as gaps after the step).
    missing: core::cell::RefCell<Vec<WorldDay>>,
}

impl hz::WeatherSource for OracleDays<'_> {
    fn hours(&self, day: WorldDay) -> Vec<HazardHour> {
        match self.wx.hazard_hours(self.lat, self.lon, self.clock.day_start(LocalDay(day)), self.hours) {
            Some(rows) if !rows.is_empty() => rows,
            _ => {
                self.missing.borrow_mut().push(day);
                Vec::new()
            }
        }
    }
    fn month(&self, day: WorldDay) -> MonthClimate {
        self.wx.month_climate(self.lat, self.lon, self.clock.day_start(LocalDay(day))).unwrap_or(self.month)
    }
}

/// Gap: nobody gave the place graph of the site, so only the homes of its people are known places.
pub const NO_GRAPH_GAP: &str = "sim.hazards.no_place_graph";
/// Gap: living residents of the site have no whereabouts row, or stand in a place that is not a place
/// of the site, or have no home on a day nobody steps them (`stand_of`). The pass puts them in no place
/// (no roof is assumed).
pub const NO_PLACE_GAP: &str = "sim.hazards.no_place";

/// The home a place belongs to: the nearest of the place itself and its parents that is a home of
/// somebody (a room or a yard belongs to the entry of its dwelling, DECISIONS 32).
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

/// \[NEW\] The places of a site as the hazard stepper reads them, in id order: every place of its graph,
/// indoor and outdoor, and the homes the graph does not have (a home is a roof).
pub fn places_of(graph: Option<&PlaceGraph>, homes: &BTreeSet<PlaceId>) -> Vec<PlaceInfo> {
    let mut out: BTreeMap<PlaceId, PlaceInfo> = homes.iter().map(|h| (*h, PlaceInfo { id: *h, indoor: true, home: Some(*h), ground_burns: false })).collect();
    if let Some(g) = graph {
        let by_id: BTreeMap<PlaceId, &Place> = g.places.iter().map(|p| (p.id, p)).collect();
        for p in &g.places {
            out.insert(p.id, PlaceInfo { id: p.id, indoor: p.is_indoors(), home: home_of(p, &by_id, homes), ground_burns: hz::ground_burns(p.kind) });
        }
    }
    out.into_values().collect()
}

/// The places of a site now (`places_of`): its graph and the homes of its living residents.
pub(crate) fn site_places(st: &WorldState, or: &WorldOracles, site: SiteId) -> Vec<PlaceInfo> {
    let homes: BTreeSet<PlaceId> = st.residents(site).into_iter().filter_map(|pid| st.people.get(pid)?.ext.home).collect();
    places_of(or.place_graph(site), &homes)
}

/// Where a person stands when a hazard pass runs.
pub(crate) enum Stand<'a> {
    /// In a place of the site.
    In(&'a PlaceInfo),
    /// On the road: in no place, under the open sky.
    Road,
    /// No known place, or one the site does not have (`NO_PLACE_GAP`).
    Unknown,
}

/// Where a person of the site stands on the day that ends at `at`, among its `places` (sorted by id):
/// where the whereabouts registry has him if the people of the site are stepped (Active or Scene) through
/// that day, or if a scene holds him. A day that ends at or before `st.now` (the start of the slice being
/// advanced) is caught up: the clock passed it before, so nobody was stepped through it, whatever the tier
/// is now, and the registry tells of a later moment. Nobody moves the people of such days: they are at home.
pub(crate) fn stand_of<'a>(st: &WorldState, places: &'a [PlaceInfo], pid: PersonId, at: Instant) -> Stand<'a> {
    let Some(p) = st.people.get(pid) else { return Stand::Unknown };
    let stepped = at > st.now && st.sites.get(p.core.site).is_some_and(|s| matches!(s.lod, Lod::Active | Lod::Scene));
    let here = if stepped || p.scene_held.is_some() {
        match st.whereabouts.where_is(ActorId::Person(pid)) {
            Some(w) if w.transit.is_some() => return Stand::Road,
            w => w.map(|w| w.place),
        }
    } else {
        p.ext.home
    };
    here.and_then(|h| places.binary_search_by_key(&h, |p| p.id).ok()).map_or(Stand::Unknown, |i| Stand::In(&places[i]))
}

/// Steps the local hazards of `site` over the local day `day` (the day that just ended at `at`).
/// Limit: the pass runs at the day boundary and the registry saves no history, so every event of the
/// day meets people where they stand at `at` (`stand_of`), not where they stood at its own hour.
pub fn local_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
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
    let start = clock.day_start(day);
    let (Some(rows), Some(month)) = (wx.hazard_hours(lat, lon, start, hours), wx.month_climate(lat, lon, start)) else {
        out.extend(st.gap("sim.hazards.no_hourly_weather", format!("{site:?}")));
        return out;
    };
    if rows.is_empty() {
        out.extend(st.gap("sim.hazards.no_hourly_weather", format!("{site:?}")));
        return out;
    }
    let src = OracleDays { wx: wx.as_ref(), lat, lon, clock, hours, month, missing: core::cell::RefCell::new(Vec::new()) };
    // Residents where they stand (`stand_of`). A home counts as lost wherever its owner stands.
    let residents = st.residents(site);
    let places = site_places(st, or, site);
    let mut people: Vec<PersonInfo> = Vec::new();
    let mut unplaced = false;
    for pid in &residents {
        let Some(p) = st.people.get(*pid) else { continue };
        let place = match stand_of(st, &places, *pid, at) {
            Stand::In(info) => Some(info.id),
            Stand::Road => None,
            Stand::Unknown => {
                // The scene that holds a person knows where he is; this pass does not harm him.
                unplaced |= p.scene_held.is_none();
                None
            }
        };
        let (h_m, kg) = p.body.as_ref().map(|b| (b.profile.cm / 100.0, b.profile.kg)).unwrap_or((1.7, 70.0));
        people.push(PersonInfo { id: *pid, place, home: p.ext.home, height_m: h_m, mass_kg: kg, alive: p.core.alive, in_scene: p.scene_held.is_some() });
    }
    if or.place_graph(site).is_none() {
        out.extend(st.gap(NO_GRAPH_GAP, format!("{site:?}")));
    }
    if unplaced {
        out.extend(st.gap(NO_PLACE_GAP, format!("{site:?}")));
    }
    let tables = hz::tables_for(&hsite, f64::from(day_min));
    let dice = site_dice(st.seed, site);
    let params = hz::HazardParams::default();
    let mut ledger = st.sites.get_mut(site).map(|s| core::mem::take(&mut s.hazards)).unwrap_or_default();
    // Days the stepper did not see (rollups, a site that just became simulated) are caught up day
    // by day by `hz::daily` (w1 3.28: at most `catch_up_days`; beyond that it reports a gap).
    let ctx = hz::SettlementCtx { site: &hsite, tables: &tables, weather: &src, day_min: i64::from(day_min), settle_km: sim_footprint_km(residents.len()), tech, places: &places, people: &people, hearths: NO_HEARTHS, dice: &dice, params: &params };
    let fx = hz::daily(&mut ledger, &ctx, wd);
    for d in src.missing.take() {
        out.extend(st.gap("sim.hazards.no_hourly_weather", format!("{site:?}:d{d}")));
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.hazards = ledger;
    }
    out.extend(apply_world_effects(st, or, site, day, at, &fx));
    out
}

/// Applies the effects of the hazard stepper through the world's writers.
pub fn apply_world_effects(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, fx: &[WorldEffect]) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut deaths: Vec<(PersonId, String)> = Vec::new();
    let mut moved = false;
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
            WorldEffect::Wound { person, wound, .. } => {
                let w = [Effect::Wound { who: ActorId::Person(*person), wound: wound.clone() }];
                match apply_effects(st, or, &w, None, at) {
                    Ok(ev) => out.extend(ev),
                    Err(err) => out.extend(st.gap("sim.hazards.wound", format!("{person:?}:{err}"))),
                }
            }
            WorldEffect::Death { person, cause, .. } => deaths.push((*person, format!("{cause:?}").to_lowercase())),
            // He ran from a burning place that is not his home: he still has one.
            WorldEffect::Fled { event, person, displaced: None } => out.push(SimEvent::Hazard { site, kind: "fled".to_string(), detail: format!("{event}:{person:?}") }),
            WorldEffect::Displaced { person, displaced, .. } | WorldEffect::Fled { person, displaced: Some(displaced), .. } => {
                let cause = format!("{:?}", displaced.cause).to_lowercase();
                if let Some(p) = st.people.get_mut(*person) {
                    if let Some(a) = p.ext.address {
                        p.ext.displaced = Some(crate::wide::Displaced { day, cause: cause.clone(), from: a });
                        moved = true;
                    }
                }
                out.push(SimEvent::Displaced { who: *person, cause });
            }
            WorldEffect::PriceShock { shock } => out.push(SimEvent::Hazard { site, kind: "price_shock".to_string(), detail: format!("{:?}:{}", shock.good, shock.factor) }),
            WorldEffect::PriceShockEnded { good } => out.push(SimEvent::Hazard { site, kind: "price_shock_ended".to_string(), detail: format!("{good:?}") }),
            WorldEffect::Rumour { cause, .. } => {
                let kind = format!("{cause:?}").to_lowercase();
                crate::wide::rumor(st, site, &kind, day, RUMOUR_IMPORTANCE, at);
            }
        }
    }
    out.extend(apply_deaths(st, &deaths, at));
    if moved {
        crate::homes::assign(st);
    }
    out
}

/// Share of the cataclysm day hazard a person meets in an indoor place \[NEW\] \[unverified\]
/// (p5 8.6 shelter: a common house shelters less than `Shelter::reinforced`).
pub const HOME_SHELTER: f64 = 0.7;

/// Steps the cataclysm consequences of one local day at a site (p5 8.6, s10 6.1) \[NEW\]: the
/// integrated hazard of every acting node over the day (`CataclysmWorld::exposure` on `[t0, t1]`,
/// open-air shelter) gives the onsets of nodes reaching the site (reported once each, as
/// `Hazard { kind: "cataclysm" }`), and each living resident not held by a scene dies with one keyed
/// roll against `1 - exp(-H)` (H times `HOME_SHELTER` for who stands in an indoor place of the site at
/// `at`, the same limit as `local_day`; no shelter outdoors, on the road or in an unknown place, the last
/// with `NO_PLACE_GAP`). The cause is the node kind with the largest integrated hazard. No schedule =
/// nothing happens (a world without cataclysms is a valid configuration); a failed query is a gap.
pub fn cataclysm_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(cw) = or.cataclysm.as_ref() else { return out };
    let Some(s) = st.sites.get(site) else { return out };
    let (lat, lon, day_min) = (s.lat, s.lon, s.day_min);
    // Cataclysm time is Julian years since the world epoch (C4, `cataclysm::years_of`).
    let t1 = we_hazards::cataclysm::years_of(&st.epoch, at);
    let t0 = we_hazards::cataclysm::years_of(&st.epoch, at.saturating_add(we_core::time::Span::minutes(-i64::from(day_min)))).max(0.0);
    let open_air = we_hazards::cataclysm::Shelter { factor: Default::default() };
    // One scan of the schedule for the day (`CataclysmWorld::day_at`): the exposure over the day
    // and every node acting at the site at any time of the day, including those that need not
    // kill (ash fall, crop failure, light shaking) and those shorter than a day
    // (requests/we-sim.md 21, 25).
    let day_at = match cw.day_at(lat, lon, t0, t1, we_hazards::cataclysm::Detail::Near, &open_air) {
        Ok(x) => x,
        Err(e) => {
            out.extend(st.gap("sim.hazards.cataclysm", format!("{site:?}:{e}")));
            return out;
        }
    };
    let ex = day_at.exposure;
    let quiet: std::collections::BTreeMap<String, we_hazards::cataclysm::ActiveNode> = day_at.acting.into_iter().map(|a| (a.node.clone(), a)).collect();
    let mut seen = st.sites.get(site).map(|s| s.cataclysm_seen.clone()).unwrap_or_default();
    for a in quiet.values() {
        if !ex.iter().any(|x| x.node == a.node) && seen.insert(a.node.clone()) {
            out.push(SimEvent::Hazard { site, kind: "cataclysm".to_string(), detail: format!("{}:{:?}:{:?}", a.node, a.kind, a.channel).to_lowercase() });
        }
    }
    // Food shock: the strongest food-channel node sets the grain price factor while it acts.
    let food = quiet.values().filter(|a| is_food_channel(a.channel)).map(|a| a.level).filter(|l| l.is_finite() && *l > 0.0).fold(0.0f64, f64::max);
    let factor = cataclysm_grain_factor(food);
    let old = st.sites.get(site).map(|s| s.cataclysm_price).unwrap_or(1.0);
    if (factor - old).abs() > 1e-9 {
        if factor > 1.0 {
            out.push(SimEvent::Hazard { site, kind: "cataclysm_price".to_string(), detail: format!("grain:{factor:.3}") });
        } else {
            out.push(SimEvent::Hazard { site, kind: "cataclysm_price_ended".to_string(), detail: "grain".to_string() });
        }
        if let Some(s) = st.sites.get_mut(site) {
            s.cataclysm_price = factor;
        }
    }
    let mut total = 0.0;
    let mut by_kind: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for x in &ex {
        if !(x.integrated_hazard.is_finite() && x.integrated_hazard >= 0.0) {
            continue;
        }
        if seen.insert(x.node.clone()) {
            out.push(SimEvent::Hazard { site, kind: "cataclysm".to_string(), detail: format!("{}:{:?}:{:?}", x.node, x.kind, x.channel).to_lowercase() });
        }
        total += x.integrated_hazard;
        *by_kind.entry(format!("cataclysm:{:?}", x.kind).to_lowercase()).or_insert(0.0) += x.integrated_hazard;
    }
    // Keep only nodes still acting so the set does not grow without bound.
    let acting: BTreeSet<String> = ex.iter().map(|x| x.node.clone()).chain(quiet.keys().cloned()).collect();
    seen.retain(|n| acting.contains(n));
    if let Some(s) = st.sites.get_mut(site) {
        s.cataclysm_seen = seen;
    }
    if !(total > 0.0) {
        return out;
    }
    let cause = by_kind.iter().max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0))).map(|(k, _)| k.clone()).unwrap_or_else(|| "cataclysm".to_string());
    let roll = crate::det::stream(st.seed, crate::det::D_WIDE).sub("cataclysm").sub(site).sub(day);
    let places = site_places(st, or, site);
    let mut deaths = Vec::new();
    let mut unplaced = false;
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else { continue };
        if !p.core.alive || p.scene_held.is_some() {
            continue;
        }
        let h = match stand_of(st, &places, pid, at) {
            Stand::In(info) if info.indoor => total * HOME_SHELTER,
            Stand::In(_) | Stand::Road => total,
            Stand::Unknown => {
                unplaced = true;
                total
            }
        };
        if roll.unit(pid) < 1.0 - we_core::math::exp(-h) {
            deaths.push((pid, cause.clone()));
        }
    }
    if unplaced {
        out.extend(st.gap(NO_PLACE_GAP, format!("{site:?}")));
    }
    out.extend(apply_deaths(st, &deaths, at));
    out
}

/// Largest extra grain price share a cataclysm food shock adds \[NEW\] \[unverified\]: x3 at most
/// (historic famine years, e.g. 1816, saw grain prices two to three times normal).
pub const CATACLYSM_GRAIN_MAX: f64 = 2.0;

/// Channels that hit the harvest \[NEW\].
pub fn is_food_channel(c: we_hazards::cataclysm::HazardChannel) -> bool {
    use we_hazards::cataclysm::HazardChannel as C;
    matches!(c, C::CropFailure | C::Drought | C::Hunger | C::Ash | C::Cooling)
}

/// Grain price factor of a food-channel level \[NEW\]: 1 + MAX * (1 - exp(-level)).
pub fn cataclysm_grain_factor(level: f64) -> f64 {
    if !(level.is_finite() && level > 0.0) {
        return 1.0;
    }
    1.0 + CATACLYSM_GRAIN_MAX * (1.0 - we_core::math::exp(-level))
}

/// Grain price factor of a site today (1 when there is no open shock), for the economy: the local
/// hazard shock times the cataclysm food shock.
pub fn grain_price_factor(st: &WorldState, site: SiteId) -> f64 {
    let local = st.sites.get(site).and_then(|s| s.hazards.prices.get(&hz::Good::Grain)).map(|p| p.factor).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(1.0);
    let cat = st.sites.get(site).map(|s| s.cataclysm_price).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(1.0);
    local * cat
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracles::{GraphRoads, WeatherSample};
    use crate::tests::{site_a, spot, world, Mild};
    use std::sync::Arc;
    use we_contracts::scales::{Light, PlaceKind};
    use we_core::time::Span;

    const HOUSE: PlaceId = PlaceId(301);
    const FIELD: PlaceId = PlaceId(304);

    /// Calm dry days with hourly rows: nothing happens but the event a test puts into the ledger.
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
        let s = st.sites.get_mut(site_a()).expect("site");
        let clock = s.clock(epoch);
        let d = clock.local(now).day.0 + 3;
        s.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
        s.hazards.state.day = Some(d - 1);
        let data = hz::HazardKind::Storm { gust_ms: 20.0, level: 0, trees: 1.0, cover: 1.0 };
        s.hazards.events.push(hz::HazardEvent { id: "only.x".to_string(), day: d, minute: 600, dur_min: 60, near: true, start: d * i64::from(s.day_min) + 600, data });
        let at = clock.day_start(LocalDay(d + 1));
        st.now = at.saturating_add(Span::minutes(past));
        let ev = local_day(&mut st, &or, site_a(), LocalDay(d), at);
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards"))), "{ev:?}");
        ids.iter().map(|pid| {
            let p = st.person(*pid).expect("p");
            !p.core.alive || !p.body.as_ref().expect("body").wounds.is_empty()
        }).collect()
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
            let places = site_places(st, &or, site_a());
            ids[..3].iter().map(|pid| match stand_of(st, &places, *pid, at) {
                Stand::In(p) => Some(p.id),
                Stand::Road | Stand::Unknown => None,
            }).collect()
        };
        let ahead = st.now.saturating_add(Span::minutes(1));
        assert_eq!(stands(&st, ahead), [Some(HOUSE), Some(FIELD), None]);
        st.set_site_lod(site_a(), Lod::Active).expect("lod");
        assert_eq!(stands(&st, ahead), [Some(FIELD); 3]);
        assert_eq!(stands(&st, st.now), [Some(HOUSE), Some(FIELD), None], "a day caught up");
    }

    #[test]
    fn settlement_disc_grows_with_population() {
        assert_eq!(settle_km(0), MIN_SETTLE_KM);
        assert!(settle_km(1_000_000) > settle_km(10_000));
        assert!((settle_km(3_000_000) - (1000.0 / core::f64::consts::PI).sqrt()).abs() < 1e-9);
    }
}
