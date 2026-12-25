//! Local hazards of a settlement (w1 3.28, s10 2.1-2.6, 6.1) run by the daily pipeline: the
//! we-hazards day stepper over the site's facts from the planet and hourly weather from the
//! [`WeatherOracle`](crate::oracles::WeatherOracle), and every resulting `WorldEffect` applied
//! through the world's single writers (wounds via `apply_effects`, deaths via `life`, displacement
//! and rumour via `wide`). Household fires stay with `wide` (one roll per address), so the stepper
//! is given no hearths. Missing planet or weather data is a gap, never a substituted site or sky.
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::life::apply_deaths;
use crate::oracles::{WeatherOracle, WorldOracles};
use crate::state::WorldState;
use std::collections::BTreeSet;
use we_checks::{DiceScope, DiceSource};
use we_contracts::effect::Effect;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{DayClock, Instant, LocalDay};
use we_hazards::local::{self as hz, HazardHour, MonthClimate, PersonInfo, PlaceInfo, WorldDay, WorldEffect};

/// Settled people per km2 used to size the settlement disc of the stepper \[NEW\] \[unverified\].
pub const SETTLED_PER_KM2: f64 = 3000.0;
/// Smallest settlement radius, km \[NEW\] \[unverified\].
pub const MIN_SETTLE_KM: f64 = 0.3;
/// Importance of an eyewitness hazard rumour (w1 3.28) \[unverified\].
pub const RUMOUR_IMPORTANCE: f64 = 0.7;

/// Radius of a settlement disc from its population (area = pop / density) \[NEW\].
/// No hearths for the house-fire roll of `we_hazards::local::daily`: household fires are rolled
/// per address in `wide` (an empty list switches the hazards roll off by its contract).
const NO_HEARTHS: &[we_hazards::local::Hearth] = &[];

pub fn settle_km(population: u64) -> f64 {
    ((population as f64 / SETTLED_PER_KM2) / core::f64::consts::PI).sqrt().max(MIN_SETTLE_KM)
}

/// Radius of the simulated part of a settlement, km \[NEW\] (integration v2, life:WB-05): the disc
/// whose area is the plots of the `residents` materialised persons at `SETTLED_PER_KM2` (at least
/// one plot). Every hazard outcome of the stepper lands on one of their homes, so the lightning
/// catch area and the reach of a fire front are those of the simulated homes, not of the whole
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

/// Steps the local hazards of `site` over the local day `day` (the day that just ended at `at`).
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
    // Settlement graph: one indoor place per home, residents at home unless held by a scene.
    let residents = st.residents(site);
    let mut homes: BTreeSet<PlaceId> = BTreeSet::new();
    let mut people: Vec<PersonInfo> = Vec::new();
    for pid in &residents {
        let Some(p) = st.people.get(*pid) else { continue };
        if let Some(h) = p.ext.home {
            homes.insert(h);
        }
        let (h_m, kg) = p.body.as_ref().map(|b| (b.profile.cm / 100.0, b.profile.kg)).unwrap_or((1.7, 70.0));
        people.push(PersonInfo { id: *pid, place: p.ext.home, home: p.ext.home, height_m: h_m, mass_kg: kg, alive: p.core.alive, in_scene: p.scene_held.is_some() });
    }
    let places: Vec<PlaceInfo> = homes.iter().map(|h| PlaceInfo { id: *h, indoor: true, home: Some(*h) }).collect();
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
            WorldEffect::Displaced { person, displaced, .. } | WorldEffect::Fled { person, displaced, .. } => {
                let cause = format!("{:?}", displaced.cause).to_lowercase();
                if let Some(p) = st.people.get_mut(*person) {
                    if let Some(a) = p.ext.address.clone() {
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
                out.extend(crate::wide::rumor(st, site, &kind, day, RUMOUR_IMPORTANCE, at));
            }
        }
    }
    out.extend(apply_deaths(st, &deaths, at));
    if moved {
        crate::homes::assign(st);
    }
    out
}

/// Share of the cataclysm day hazard a person meets at home indoors \[NEW\] \[unverified\]
/// (p5 8.6 shelter: a common house shelters less than `Shelter::reinforced`).
pub const HOME_SHELTER: f64 = 0.7;

/// Steps the cataclysm consequences of one local day at a site (p5 8.6, s10 6.1) \[NEW\]: the
/// integrated hazard of every acting node over the day (`CataclysmWorld::exposure` on `[t0, t1]`,
/// open-air shelter) gives the onsets of nodes reaching the site (reported once each, as
/// `Hazard { kind: "cataclysm" }`), and each living resident not held by a scene dies with one keyed
/// roll against `1 - exp(-H)` (H times `HOME_SHELTER` when the person has a home). The cause is the
/// node kind with the largest integrated hazard. No schedule = nothing happens (a world without
/// cataclysms is a valid configuration); a failed query is a gap.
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
    let mut deaths = Vec::new();
    for pid in st.residents(site) {
        let Some(p) = st.people.get(pid) else { continue };
        if !p.core.alive || p.scene_held.is_some() {
            continue;
        }
        let h = if p.ext.home.is_some() { total * HOME_SHELTER } else { total };
        if roll.unit(pid) < 1.0 - we_core::math::exp(-h) {
            deaths.push((pid, cause.clone()));
        }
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

    #[test]
    fn settlement_disc_grows_with_population() {
        assert_eq!(settle_km(0), MIN_SETTLE_KM);
        assert!(settle_km(1_000_000) > settle_km(10_000));
        assert!((settle_km(3_000_000) - (1000.0 / core::f64::consts::PI).sqrt()).abs() < 1e-9);
    }
}
