//! The cataclysm world: lazy schedule, queries and persistence (p5 3.4, 3.10-3.12, 4).

use super::chain::{self, build_chain, field_at, ChainCtx, Shock};
use super::fill::{fill_event, max_lead, validate_forced, Fix, ForcedEventSpec};
use super::glacial::{Glacial, ICE_GRID_YEARS};
use super::input::*;
use super::stock::{measure, stores, Burst, Store};
use super::tiers::{build_tiers, invert_survivor, Tier};
use super::types::*;
use crate::physics::{geo::distance_km, DAY_YEARS, HOUR_YEARS};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use we_core::id::WorldSeed;
use we_core::math::{exp, ln};
use we_core::rng::Stream;
use we_core::store::Lru;

/// Version of the persisted state.
pub const STATE_VERSION: u32 = 3;
/// Default event limit of a query.
pub const DEFAULT_LIMIT: f64 = 2e6;
/// Expected-count budget of an automatic skip.
pub const SKIP_BUDGET: f64 = 1000.0;
/// Strength levels of an observed sign.
pub const SIGN_LEVELS: [f64; 5] = [0.2, 0.4, 0.6, 0.8, 1.0];
/// Monthly false-alarm chance per 5-degree cell (p5 3.11).
pub const FALSE_SIGNS: [(Sign, f64); 9] = [
    (Sign::GroundTremor, 0.012),
    (Sign::WellWaterChange, 0.01),
    (Sign::GroundSwell, 0.003),
    (Sign::SkyAnomaly, 0.004),
    (Sign::UnusualSeasons, 0.02),
    (Sign::PoorFields, 0.015),
    (Sign::RumorsOfSickness, 0.015),
    (Sign::PoliticalTension, 0.01),
    (Sign::OfficialWarnings, 0.004),
];
const BUCKET_CACHE: usize = 4096;
const CHAIN_CACHE: usize = 16384;
/// Blocks of bursts kept beside one of each store.
const BURST_CACHE: usize = 1024;
/// Years whose temperature chains are kept.
const THERMAL_CACHE: usize = 64;

/// Query error.
#[derive(Clone, Debug, PartialEq, thiserror::Error, Serialize, Deserialize)]
pub enum QueryError {
    #[error("invalid query field {field}: {reason}")]
    Invalid { field: String, reason: String },
    #[error("query too wide: {expected} expected events over the limit {limit}")]
    TooWide { expected: f64, limit: f64 },
}

fn qe(field: &str, reason: &str) -> QueryError {
    QueryError::Invalid {
        field: field.into(),
        reason: reason.into(),
    }
}

/// Filter of an events query.
#[derive(Clone, Debug, PartialEq)]
pub struct EventFilter {
    pub min_scale: u8,
    pub kinds: Option<BTreeSet<Kind>>,
    pub limit: f64,
}
impl Default for EventFilter {
    fn default() -> EventFilter {
        EventFilter {
            min_scale: 1,
            kinds: None,
            limit: DEFAULT_LIMIT,
        }
    }
}
impl EventFilter {
    pub fn scale(min_scale: u8) -> EventFilter {
        EventFilter {
            min_scale,
            ..EventFilter::default()
        }
    }
    fn allows(&self, k: Kind) -> bool {
        self.kinds.as_ref().is_none_or(|s| s.contains(&k))
    }
}

/// Everything needed to rebuild a world (p5 1.8): all else is derived.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CataclysmState {
    pub version: u32,
    pub seed: u64,
    pub planet: PlanetInput,
    pub tech: Vec<TechEpoch>,
    pub forced: Vec<ForcedEventSpec>,
    #[serde(default)]
    pub options: WorldOptions,
}

/// [NEW] (p5 8.6) Shelter modifiers multiplying node death rates per channel.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Shelter {
    pub factor: BTreeMap<HazardChannel, f64>,
}
impl Shelter {
    /// A reinforced building: shaking x0.3, blast x0.5, ash x0.5, radiation x0.6 [unverified].
    pub fn reinforced() -> Shelter {
        Shelter {
            factor: [
                (HazardChannel::Shaking, 0.3),
                (HazardChannel::Blast, 0.5),
                (HazardChannel::Ash, 0.5),
                (HazardChannel::Radiation, 0.6),
            ]
            .into_iter()
            .collect(),
        }
    }
    fn of(&self, c: HazardChannel) -> f64 {
        self.factor.get(&c).copied().unwrap_or(1.0)
    }
}

/// [NEW] (p5 8.6) Integrated hazard of one node over a window at a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Exposure {
    pub node: String,
    pub kind: NodeKind,
    pub channel: HazardChannel,
    /// Arrival of the node at the point, Julian years since the world epoch: its start plus the travel
    /// delay. It may lie before the window.
    pub start: f64,
    /// End of the node at the point (its end plus the travel delay); it may lie after the window.
    pub end: f64,
    pub integrated_hazard: f64,
}

/// [NEW] (p5 4) A node starting or ending inside a clock window, for the world event log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeTransition {
    CataclysmNodeStarted {
        event_id: EventId,
        node_id: String,
        kind: NodeKind,
        channel: HazardChannel,
        t: f64,
        lat: f64,
        lon: f64,
        field: Field,
        pop_share: f64,
        losses: Losses,
    },
    CataclysmNodeEnded {
        event_id: EventId,
        node_id: String,
        kind: NodeKind,
        t: f64,
    },
}
impl NodeTransition {
    pub fn t(&self) -> f64 {
        match self {
            NodeTransition::CataclysmNodeStarted { t, .. }
            | NodeTransition::CataclysmNodeEnded { t, .. } => *t,
        }
    }
}

/// [NEW] What `CataclysmWorld::day_at` reports for one window at one point.
#[derive(Clone, Debug, PartialEq)]
pub struct DayAt {
    /// Integrated hazard per lethal node over the window (as `exposure`).
    pub exposure: Vec<Exposure>,
    /// Every node acting at the point inside the window (as `acting`).
    pub acting: Vec<ActiveNode>,
}

/// Smallest event scale a query of this detail looks at.
fn detail_min_scale(detail: Detail) -> u8 {
    match detail {
        Detail::Near => 1,
        Detail::Far => 3,
    }
}

/// Strength 0..=1 of a node at `t` inside [start, end]: a straight rise to the peak, then a decay to
/// exp(-3) at the end.
fn envelope(t: f64, start: f64, peak: f64, end: f64) -> f64 {
    if t < peak && peak > start {
        (t - start) / (peak - start)
    } else if end > peak {
        exp(-3.0 * (t - peak) / (end - peak))
    } else {
        1.0
    }
}

/// Kinds whose chains can have a Cooling, Cold or Heat node (`chain::primary`, `chain::grow`).
fn moves_temperature(k: Kind) -> bool {
    matches!(
        k,
        Kind::Volcano | Kind::Impact | Kind::NuclearWar | Kind::IceAge | Kind::Greenhouse
    )
}

/// Chains that move the temperature, by the year they are asked for.
type ThermalCache = Lru<i64, Arc<Vec<Arc<Chain>>>>;
type BucketCache = Lru<(TierKey, i64), Arc<Vec<Event>>>;
type BurstCache = Lru<(usize, i64), Arc<Vec<Burst>>>;

/// One planet's cataclysms. Queries take `&self`; caches never change results.
pub struct CataclysmWorld {
    seed: u64,
    planet: PlanetInput,
    tech: Vec<TechEpoch>,
    forced_specs: Vec<ForcedEventSpec>,
    options: WorldOptions,
    root: Stream,
    /// What the ground gathers and spends.
    stores: Vec<Store>,
    tiers: Vec<Tier>,
    fixed: Vec<Event>,
    glacial: Glacial,
    max_lookback: f64,
    bursts: Mutex<BurstCache>,
    buckets: Mutex<BucketCache>,
    chains: Mutex<Lru<EventId, Arc<Chain>>>,
    thermal: Mutex<ThermalCache>,
}

impl std::fmt::Debug for CataclysmWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CataclysmWorld")
            .field("seed", &self.seed)
            .field("tiers", &self.tiers.len())
            .field("forced", &self.forced_specs.len())
            .finish_non_exhaustive()
    }
}

impl Clone for CataclysmWorld {
    fn clone(&self) -> CataclysmWorld {
        CataclysmWorld {
            seed: self.seed,
            planet: self.planet.clone(),
            tech: self.tech.clone(),
            forced_specs: self.forced_specs.clone(),
            options: self.options.clone(),
            root: self.root,
            stores: self.stores.clone(),
            tiers: self.tiers.clone(),
            fixed: self.fixed.clone(),
            glacial: self.glacial.clone(),
            max_lookback: self.max_lookback,
            bursts: Mutex::new(Lru::new(self.stores.len() + BURST_CACHE)),
            buckets: Mutex::new(Lru::new(BUCKET_CACHE)),
            chains: Mutex::new(Lru::new(CHAIN_CACHE)),
            thermal: Mutex::new(Lru::new(THERMAL_CACHE)),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl CataclysmWorld {
    /// A world under the small bodies that meet the Earth (`RateInjection::earth`): for fixtures. The planets of the
    /// chain bring their own ([`CataclysmWorld::with_options`]).
    pub fn new(
        seed: u64,
        planet: PlanetInput,
        tech: Vec<TechEpoch>,
        forced: Vec<ForcedEventSpec>,
    ) -> Result<CataclysmWorld, InputError> {
        let options = WorldOptions {
            rates: RateInjection::earth(),
            ..WorldOptions::default()
        };
        CataclysmWorld::with_options(seed, planet, tech, forced, options)
    }

    /// A world with [NEW] options (cascade mode, injected rates, aftershocks).
    pub fn with_options(
        seed: u64,
        planet: PlanetInput,
        tech: Vec<TechEpoch>,
        forced: Vec<ForcedEventSpec>,
        options: WorldOptions,
    ) -> Result<CataclysmWorld, InputError> {
        let planet = planet.validated()?;
        validate_tech(&tech)?;
        options.rates.validate()?;
        for (i, f) in forced.iter().enumerate() {
            validate_forced(i, f, &planet)?;
        }
        let root = Stream::root(WorldSeed(seed)).domain(super::DOMAIN);
        let stores = stores(&planet, root.sub("stores"));
        let mut tiers = build_tiers(&planet, &stores, &tech, &options.rates);
        // p5 8.10 / 7.3: the candidate window must cover each tier's effective duration on this planet,
        // arrival delays included, or far regions of a big planet lose slow pandemics.
        for t in &mut tiers {
            t.lookback = t
                .lookback
                .max(effective_tail_years(t.kind, planet.radius_km));
        }
        let mut fixed = Vec::new();
        for (i, s) in forced.iter().enumerate() {
            let mut rng = root.sub(("forced", i as u64)).seq();
            let fix = Fix::of(s);
            let x = fix
                .num
                .get(super::fill::main_param(s.kind))
                .copied()
                .unwrap_or(0.0);
            let id = EventId::Forced {
                i: i as u32,
                kind: s.kind,
            };
            let mut ev = fill_event(
                id,
                s.kind,
                TierRef::Forced,
                s.scale.unwrap_or(3),
                s.t,
                f64::INFINITY,
                x,
                &mut rng,
                &planet,
                &tech,
                &fix,
            );
            deflect(root, &tech, &mut ev);
            fixed.push(ev);
        }
        if let Some(st) = &options.rates.stellar {
            for (i, s) in st.iter().enumerate() {
                let mut rng = root.sub(("stellar", i as u64)).seq();
                let mut fix = Fix::default();
                fix.num.insert("distance_pc".into(), s.distance_pc);
                let x = 1.0 / s.distance_pc;
                let scale = if s.distance_pc <= 8.0 {
                    5
                } else if s.distance_pc <= 15.0 {
                    4
                } else if s.distance_pc <= 30.0 {
                    3
                } else {
                    2
                };
                let mut ev = fill_event(
                    EventId::Stellar(i as u32),
                    Kind::Supernova,
                    TierRef::Stellar,
                    scale,
                    s.t,
                    f64::INFINITY,
                    x,
                    &mut rng,
                    &planet,
                    &tech,
                    &fix,
                );
                if let EventParams::Supernova {
                    ozone_loss,
                    dose_gy,
                    radiation_death,
                    ..
                } = &mut ev.params
                {
                    if let Some(o) = s.ozone_loss.filter(|_| planet.o2_bar > 0.0) {
                        *ozone_loss = o;
                    }
                    if let Some(d) = s.dose_gy {
                        *dose_gy = d;
                        let d4 = d * d * d * d;
                        *radiation_death = 0.95 * d4 / (d4 + 256.0);
                    }
                }
                fixed.push(ev);
            }
        }
        let glacial = Glacial::new(planet.ice_swings.clone(), planet.glacial_sensitivity);
        let max_lookback = tiers.iter().map(|t| t.lookback).fold(0.0, f64::max);
        Ok(CataclysmWorld {
            seed,
            planet,
            tech,
            forced_specs: forced,
            options,
            root,
            bursts: Mutex::new(Lru::new(stores.len() + BURST_CACHE)),
            stores,
            tiers,
            fixed,
            glacial,
            max_lookback,
            buckets: Mutex::new(Lru::new(BUCKET_CACHE)),
            chains: Mutex::new(Lru::new(CHAIN_CACHE)),
            thermal: Mutex::new(Lru::new(THERMAL_CACHE)),
        })
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }
    pub fn planet(&self) -> &PlanetInput {
        &self.planet
    }
    pub fn tiers(&self) -> &[Tier] {
        &self.tiers
    }
    /// \[NEW\] The stores behind the quakes, the eruptions and the floods of basalt.
    pub fn stores(&self) -> &[Store] {
        &self.stores
    }
    pub fn options(&self) -> &WorldOptions {
        &self.options
    }

    /// The persisted state.
    pub fn state(&self) -> CataclysmState {
        CataclysmState {
            version: STATE_VERSION,
            seed: self.seed,
            planet: self.planet.clone(),
            tech: self.tech.clone(),
            forced: self.forced_specs.clone(),
            options: self.options.clone(),
        }
    }
    /// Rebuild from a state.
    pub fn from_state(s: CataclysmState) -> Result<CataclysmWorld, InputError> {
        if s.version != STATE_VERSION {
            return Err(InputError::new(
                "version",
                format!("unsupported version {}", s.version),
            ));
        }
        CataclysmWorld::with_options(s.seed, s.planet, s.tech, s.forced, s.options)
    }
    /// [NEW] Add a forced event (the ledger records it with the state for replay). Returns its id.
    pub fn force(&mut self, spec: ForcedEventSpec) -> Result<EventId, InputError> {
        let mut forced = self.forced_specs.clone();
        forced.push(spec);
        let w = CataclysmWorld::with_options(
            self.seed,
            self.planet.clone(),
            self.tech.clone(),
            forced,
            self.options.clone(),
        )?;
        *self = w;
        let i = self.forced_specs.len() - 1;
        Ok(EventId::Forced {
            i: i as u32,
            kind: self.forced_specs[i].kind,
        })
    }

    fn bursts(&self, si: usize, index: i64) -> Arc<Vec<Burst>> {
        if let Some(v) = lock(&self.bursts).get(&(si, index)) {
            return v.clone();
        }
        let seeds = self.root.sub(("store", si as u64));
        let v = Arc::new(self.stores[si].bursts(seeds, index));
        lock(&self.bursts).insert((si, index), v.clone());
        v
    }

    /// The bursts of a tier in [a, b) in order of time: when, the store and the measure.
    fn spent(&self, tier: &Tier, a: f64, b: f64) -> Vec<(f64, usize, f64)> {
        let mut out = Vec::new();
        for (si, s) in self.stores.iter().enumerate() {
            // A store that never gives so much is not asked.
            if s.kind() != tier.kind || measure(tier.kind, s.never_above()) <= tier.lo {
                continue;
            }
            for index in s.block_at(a)..=s.block_at(b) {
                let v = self.bursts(si, index);
                let from = v.partition_point(|x| x.0 < a);
                for &(t, size) in v[from..].iter().take_while(|x| x.0 < b) {
                    let x = measure(tier.kind, size).max(super::stock::least(tier.kind));
                    if tier.lo <= x && x < tier.hi {
                        out.push((t, si, x));
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        out
    }

    fn bucket(&self, ti: usize, index: i64) -> Arc<Vec<Event>> {
        let tier = &self.tiers[ti];
        let key = (tier.key, index);
        if let Some(v) = lock(&self.buckets).get(&key) {
            return v.clone();
        }
        let kp = tier.key.key_part();
        let l = tier.bucket_years;
        // When, and what is spent then; what comes from outside is drawn below.
        let when: Vec<(f64, Option<(usize, f64)>)> = if tier.survivor.is_some() {
            let mut rng = self.root.sub(("bucket", kp, index)).seq();
            let count = rng.poisson(tier.rate * l);
            let mut times: Vec<f64> = (0..count)
                .map(|_| index as f64 * l + rng.unit() * l)
                .collect();
            times.sort_by(f64::total_cmp);
            times.into_iter().map(|t| (t, None)).collect()
        } else {
            self.spent(tier, index as f64 * l, (index + 1) as f64 * l)
                .into_iter()
                .map(|(t, si, x)| (t, Some((si, x))))
                .collect()
        };
        let mut out = Vec::new();
        for (i, &(t, burst)) in when.iter().enumerate() {
            let mut er = self.root.sub(("event", kp, index, i as u64)).seq();
            er.unit(); // reserved draw: keeps the stream layout stable
            if let Some((w0, w1)) = tier.tech_window {
                if !(w0 <= t && t < w1) {
                    continue; // p5 7.7: the index is still consumed (ids have gaps)
                }
            }
            let u = er.unit();
            let mut fix = Fix::default();
            let x = match (burst, &tier.survivor) {
                (Some((si, x)), _) => {
                    fix.place = Some(self.stores[si].place.clone());
                    x
                }
                (None, Some(law)) => invert_survivor(law, tier.lo, tier.hi, u),
                (None, None) => continue,
            };
            let id = EventId::Tier {
                tier: tier.key,
                bucket: index,
                i: i as u32,
            };
            let mut ev = fill_event(
                id,
                tier.kind,
                TierRef::Tier,
                tier.scale,
                t,
                tier.lookback,
                x,
                &mut er,
                &self.planet,
                &self.tech,
                &fix,
            );
            deflect(self.root, &self.tech, &mut ev);
            out.push(ev);
        }
        let v = Arc::new(out);
        lock(&self.buckets).insert(key, v.clone());
        v
    }

    /// Scheduled events of one tier with t in [a, b].
    fn tier_events(&self, ti: usize, a: f64, b: f64, out: &mut Vec<Event>, half_open: bool) {
        let (i0, i1) = self.tiers[ti].buckets(a, b);
        for idx in i0..=i1 {
            for e in self.bucket(ti, idx).iter() {
                if e.t >= a && (if half_open { e.t < b } else { e.t <= b }) {
                    out.push(e.clone());
                }
            }
        }
    }

    fn ice_event(&self, i: i64) -> Option<Event> {
        let (coldest, end) = self.glacial.onset(i)?;
        let t = i as f64 * ICE_GRID_YEARS;
        let mut rng = self.root.sub(("ice", i)).seq();
        let mut fix = Fix::default();
        fix.num.insert("cooling_k".into(), -coldest);
        fix.num.insert("duration_years".into(), end - t);
        Some(fill_event(
            EventId::Ice(i),
            Kind::IceAge,
            TierRef::Orbital,
            4,
            t,
            end - t + 1.0,
            -coldest,
            &mut rng,
            &self.planet,
            &self.tech,
            &fix,
        ))
    }

    fn ice_events(&self, t0: f64, t1: f64, half_open: bool) -> Vec<Event> {
        let a = (t0 / ICE_GRID_YEARS).ceil() as i64;
        let b = (t1 / ICE_GRID_YEARS).floor() as i64;
        (a..=b)
            .filter_map(|i| self.ice_event(i))
            .filter(|e| e.t >= t0 && (if half_open { e.t < t1 } else { e.t <= t1 }))
            .collect()
    }

    /// Expected scheduled events in [t0, t1) at scale >= min_scale.
    pub fn expected_count(&self, t0: f64, t1: f64, min_scale: u8) -> f64 {
        self.tiers
            .iter()
            .filter(|t| t.scale >= min_scale)
            .map(|t| t.expected(t0, t1))
            .sum()
    }

    /// Events with t in [t0, t1), sorted by (t, id).
    pub fn events(&self, t0: f64, t1: f64, filter: EventFilter) -> Result<Vec<Event>, QueryError> {
        if !t0.is_finite() || !t1.is_finite() {
            return Err(qe("t", "must be finite"));
        }
        if t1 < t0 {
            return Err(qe("t1", "t1 < t0"));
        }
        let expected: f64 = self
            .tiers
            .iter()
            .filter(|t| t.scale >= filter.min_scale && filter.allows(t.kind))
            .map(|t| t.expected(t0, t1))
            .sum();
        if expected > filter.limit {
            return Err(QueryError::TooWide {
                expected,
                limit: filter.limit,
            });
        }
        let mut out = Vec::new();
        for ti in 0..self.tiers.len() {
            let t = &self.tiers[ti];
            if t.scale >= filter.min_scale && filter.allows(t.kind) {
                self.tier_events(ti, t0, t1, &mut out, true);
            }
        }
        for e in &self.fixed {
            if e.scale >= filter.min_scale && filter.allows(e.kind) && e.t >= t0 && e.t < t1 {
                out.push(e.clone());
            }
        }
        if filter.min_scale <= 4 && filter.allows(Kind::IceAge) {
            out.extend(self.ice_events(t0, t1, true));
        }
        out.sort_by(|a, b| a.t.total_cmp(&b.t).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    /// One event by id.
    pub fn event(&self, id: &EventId) -> Option<Event> {
        match id {
            EventId::Tier { tier, bucket, i } => {
                let ti = self.tiers.iter().position(|t| t.key == *tier)?;
                self.bucket(ti, *bucket)
                    .iter()
                    .find(|e| e.id == *id)
                    .cloned()
                    .filter(|_| *i < u32::MAX)
            }
            EventId::Forced { .. } | EventId::Stellar(_) => {
                self.fixed.iter().find(|e| e.id == *id).cloned()
            }
            EventId::Ice(i) => self.ice_event(*i),
        }
    }

    fn chain_ctx(&self) -> ChainCtx<'_> {
        ChainCtx {
            planet: &self.planet,
            root: self.root,
            cascade: self.options.cascade,
            aftershocks: self.options.aftershocks.unwrap_or(true),
        }
    }

    fn chain_of(&self, ev: &Event) -> Arc<Chain> {
        if let Some(c) = lock(&self.chains).get(&ev.id) {
            return c.clone();
        }
        let c = Arc::new(build_chain(&self.chain_ctx(), ev));
        lock(&self.chains).insert(ev.id, c.clone());
        c
    }

    /// The chain of an event (shared, immutable).
    pub fn chain(&self, id: &EventId) -> Option<Arc<Chain>> {
        let ev = self.event(id)?;
        Some(self.chain_of(&ev))
    }

    /// [NEW] Region shocks of an event's physical stages (p5 8.2).
    pub fn shocks(&self, id: &EventId) -> Option<Vec<Shock>> {
        self.chain(id).map(|c| chain::shocks(&c, &self.planet))
    }

    /// Glacial index at t.
    pub fn glacial_index(&self, t: f64) -> f64 {
        self.glacial.index(t)
    }
    /// Glacial baseline at t.
    pub fn baseline(&self, t: f64) -> Baseline {
        self.glacial.baseline(t)
    }

    /// The chains that may move the temperature some time in the year that contains `t`. Their fields are
    /// global, so no place is asked for.
    fn thermal_chains(&self, t: f64) -> Arc<Vec<Arc<Chain>>> {
        let year = t.floor() as i64;
        if let Some(v) = lock(&self.thermal).get(&year) {
            return v.clone();
        }
        let from = year as f64;
        let chains = self.candidate_chains(0.0, 0.0, from, from + 1.0, 1, false, moves_temperature);
        let has = |c: &Arc<Chain>| {
            c.nodes.iter().any(|n| {
                matches!(
                    n.channel,
                    HazardChannel::Cooling | HazardChannel::Cold | HazardChannel::Heat
                )
            })
        };
        let v = Arc::new(chains.into_iter().filter(has).collect::<Vec<_>>());
        lock(&self.thermal).insert(year, v.clone());
        v
    }

    /// (veils, slow change) at a point at `t`, K: the cooling of dust, soot and sulfate (>= 0), and ice and
    /// warming together (below 0 = colder). Chains add up; within one chain the strongest node of a channel
    /// counts, because the runaway greenhouse holds the warming that began it.
    fn temperature_parts(&self, lat: f64, lon: f64, t: f64) -> (f64, f64) {
        // No temperature field depends on the coast or the height.
        let site = QuerySite {
            coast_km: 0.0,
            elev_m: 0.0,
        };
        let (mut veil, mut slow) = (0.0, self.baseline(t).temp_anomaly_k);
        for c in self.thermal_chains(t).iter() {
            let (mut cooling, mut cold, mut heat) = (0.0f64, 0.0f64, 0.0f64);
            for n in &c.nodes {
                let most = match n.channel {
                    HazardChannel::Cooling => &mut cooling,
                    HazardChannel::Cold => &mut cold,
                    HazardChannel::Heat => &mut heat,
                    _ => continue,
                };
                let (value, _, delay) =
                    field_at(&n.field, n.lat, n.lon, lat, lon, site, &self.planet);
                let (start, peak, end) = (n.t_start + delay, n.t_peak + delay, n.t_end + delay);
                if start <= t && t <= end {
                    *most = most.max(value * envelope(t, start, peak, end));
                }
            }
            veil += cooling;
            slow += heat - cold;
        }
        (veil, slow)
    }

    /// \[NEW\] Change of the air temperature at a point at `t` (Julian years since the world epoch), K, against
    /// the climate of the planet at the world start. The climate of the planet model is that of the start, so
    /// slow changes (the glacial cycle, ice ages, warming) count as their difference from it; a veil of dust,
    /// soot or sulfate is a passing event and counts whole, also one that already hangs at the start.
    pub fn temperature_anomaly_k(&self, lat: f64, lon: f64, t: f64) -> Result<f64, QueryError> {
        CataclysmWorld::check_point(lat, lon, t)?;
        let (veil, slow) = self.temperature_parts(lat, lon, t);
        let (_, slow_at_start) = self.temperature_parts(lat, lon, 0.0);
        Ok(slow - slow_at_start - veil)
    }

    fn check_point(lat: f64, lon: f64, t: f64) -> Result<(), QueryError> {
        if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
            return Err(qe("lat", "finite, in [-90, 90]"));
        }
        if !lon.is_finite() {
            return Err(qe("lon", "must be finite"));
        }
        if !t.is_finite() {
            return Err(qe("t", "must be finite"));
        }
        Ok(())
    }

    fn default_site(&self, lat: f64, lon: f64) -> QuerySite {
        match chain::nearest_region(&self.planet.regions, lat, lon, self.planet.radius_km) {
            Some(r) => QuerySite {
                coast_km: r.coast_km,
                elev_m: r.elev_m,
            },
            None => QuerySite {
                coast_km: 200.0,
                elev_m: 100.0,
            },
        }
    }

    /// Upper bound of a purely local event's footprint (None = wider).
    pub fn local_reach_km(ev: &Event) -> Option<f64> {
        let fp = match &ev.params {
            EventParams::Earthquake {
                mw,
                offshore,
                thrust,
                rupture_km,
                ..
            } => {
                if *offshore && *thrust && *mw >= 7.5 {
                    return None;
                }
                return Some(chain::quake_reach_km(*mw, *rupture_km));
            }
            EventParams::Drought { radius_km, .. } | EventParams::CropBlight { radius_km, .. } => {
                *radius_km
            }
            EventParams::ReactorAccident {
                contamination_km, ..
            } => contamination_km / 2.0,
            EventParams::StationFall { footprint_km, .. } => *footprint_km,
            _ => return None,
        };
        Some(2.5 * fp.max(300.0))
    }

    /// False: a purely local event whose footprint ends before the point.
    fn may_reach(&self, ev: &Event, lat: f64, lon: f64) -> bool {
        let Some(reach) = CataclysmWorld::local_reach_km(ev) else {
            return true;
        };
        // The latitude gap alone is a lower bound of the great-circle distance: a cheap first test before
        // the full distance.
        let lat_gap_km = (ev.lat - lat).abs() * (we_core::math::PI / 180.0) * self.planet.radius_km;
        !(lat_gap_km > reach
            || distance_km(ev.lat, ev.lon, lat, lon, self.planet.radius_km) > reach)
    }

    /// Chains of the kinds asked for that may act at a point some time in [ta, tb].
    #[allow(clippy::too_many_arguments)]
    fn candidate_chains(
        &self,
        lat: f64,
        lon: f64,
        ta: f64,
        tb: f64,
        min_scale: u8,
        use_filter: bool,
        kinds: fn(Kind) -> bool,
    ) -> Vec<Arc<Chain>> {
        self.chains_where(ta, tb, min_scale, kinds, &|ev| {
            !use_filter || self.may_reach(ev, lat, lon)
        })
    }

    /// Chains that may act in [ta, tb] and pass `near`, in event-id order.
    fn chains_where(
        &self,
        ta: f64,
        tb: f64,
        min_scale: u8,
        kinds: fn(Kind) -> bool,
        near: &dyn Fn(&Event) -> bool,
    ) -> Vec<Arc<Chain>> {
        // Events are filtered by reference (deflection, spatial reach) before their chain is
        // looked up; nothing is cloned. The result is in event-id order, as before.
        let mut picked: Vec<(EventId, Arc<Chain>)> = Vec::new();
        let mut consider = |ev: &Event| {
            if ev.deflected || !near(ev) {
                return;
            }
            let c = self.chain_of(ev);
            if c.t_end_effective >= ta {
                picked.push((ev.id, c));
            }
        };
        for ti in 0..self.tiers.len() {
            let t = &self.tiers[ti];
            if t.scale >= min_scale && kinds(t.kind) {
                let a = ta - t.lookback;
                let (i0, i1) = t.buckets(a, tb);
                for idx in i0..=i1 {
                    for e in self.bucket(ti, idx).iter() {
                        if e.t >= a && e.t <= tb {
                            consider(e);
                        }
                    }
                }
            }
        }
        for e in &self.fixed {
            if e.scale >= min_scale && kinds(e.kind) && e.t <= tb {
                consider(e);
            }
        }
        picked.sort_by_key(|(id, _)| *id);
        picked.into_iter().map(|(_, c)| c).collect()
    }

    /// Point hazard at (lat, lon, t). Population-level rates only.
    pub fn hazard(
        &self,
        lat: f64,
        lon: f64,
        t: f64,
        detail: Detail,
        site: Option<QuerySite>,
    ) -> Result<Hazard, QueryError> {
        self.hazard_impl(lat, lon, t, detail, site, true)
    }

    /// Hazard without the spatial prefilter (tests: the filter must not change outputs).
    #[doc(hidden)]
    pub fn hazard_unfiltered(
        &self,
        lat: f64,
        lon: f64,
        t: f64,
        detail: Detail,
        site: Option<QuerySite>,
    ) -> Result<Hazard, QueryError> {
        self.hazard_impl(lat, lon, t, detail, site, false)
    }

    fn hazard_impl(
        &self,
        lat: f64,
        lon: f64,
        t: f64,
        detail: Detail,
        site: Option<QuerySite>,
        use_filter: bool,
    ) -> Result<Hazard, QueryError> {
        CataclysmWorld::check_point(lat, lon, t)?;
        let site = site.unwrap_or_else(|| self.default_site(lat, lon));
        let chains =
            self.candidate_chains(lat, lon, t, t, detail_min_scale(detail), use_filter, |_| {
                true
            });
        Ok(self.hazard_from(&chains, lat, lon, t, detail, site))
    }

    /// The point hazard over a candidate chain list that covers `t` (any superset of
    /// `candidate_chains(t, t)` in event-id order gives the same result: nodes not acting at `t`
    /// are skipped).
    fn hazard_from(
        &self,
        chains: &[Arc<Chain>],
        lat: f64,
        lon: f64,
        t: f64,
        detail: Detail,
        site: QuerySite,
    ) -> Hazard {
        let mut channels: BTreeMap<HazardChannel, f64> = BTreeMap::new();
        let mut by_cause: BTreeMap<NodeKind, f64> = BTreeMap::new();
        let mut active = Vec::new();
        let (mut total, mut day_h) = (0.0, 0.0);
        for c in chains {
            for n in c.nodes.iter().chain(c.aftershocks.iter()) {
                let (value, death, delay) =
                    field_at(&n.field, n.lat, n.lon, lat, lon, site, &self.planet);
                let (start, peak, end) = (n.t_start + delay, n.t_peak + delay, n.t_end + delay);
                if !(start <= t && t <= end) || !(value > 0.0 || death > 0.0) {
                    continue;
                }
                let w = envelope(t, start, peak, end);
                let level = value * w;
                let e = channels.entry(n.channel).or_insert(0.0);
                *e = e.max(level);
                let share = death.clamp(0.0, 1.0 - 1e-12);
                let rate = -ln(1.0 - share) / (end - start).max(HOUR_YEARS);
                total += rate;
                day_h += rate * DAY_YEARS.min(end - t);
                if rate > 0.0 {
                    *by_cause.entry(n.kind).or_insert(0.0) += rate;
                }
                active.push(ActiveNode {
                    node: n.id.clone(),
                    kind: n.kind,
                    channel: n.channel,
                    start,
                    level,
                    death_share: death,
                    death_rate_per_year: rate,
                });
            }
        }
        let baseline = self.baseline(t);
        if baseline.temp_anomaly_k < 0.0 {
            channels.insert(HazardChannel::ColdBaseline, -baseline.temp_anomaly_k);
        }
        active.sort_by(|a, b| {
            b.death_rate_per_year
                .total_cmp(&a.death_rate_per_year)
                .then(a.node.cmp(&b.node))
        });
        Hazard {
            t,
            lat,
            lon,
            detail,
            site,
            channels,
            death_rate_per_year: total,
            death_risk_per_day: 1.0 - exp(-day_h),
            by_cause,
            active,
            baseline,
        }
    }

    /// [NEW] (p5 8.6) Integrated hazard per node over [t0, t1] at a point, with shelter modifiers.
    /// The individual roll happens in the body subsystem with its own stream.
    pub fn exposure(
        &self,
        lat: f64,
        lon: f64,
        t0: f64,
        t1: f64,
        site: Option<QuerySite>,
        shelter: &Shelter,
    ) -> Result<Vec<Exposure>, QueryError> {
        CataclysmWorld::check_point(lat, lon, t0)?;
        if !t1.is_finite() || t1 < t0 {
            return Err(qe("t1", "finite and >= t0"));
        }
        let site = site.unwrap_or_else(|| self.default_site(lat, lon));
        let chains = self.candidate_chains(lat, lon, t0, t1, 1, true, |_| true);
        Ok(self.exposure_from(&chains, lat, lon, t0, t1, site, shelter))
    }

    /// [NEW] One local day at a point in one pass (we-sim's daily cataclysm step;
    /// requests/we-sim.md 21, 25): the exposure over `[t0, t1]` (as `exposure`) and every node
    /// acting at the point at any instant of `[t0, t1]` (`acting`), from one candidate scan. `site` is
    /// the coast and the height of the settlement itself: no region stands in for it.
    #[allow(clippy::too_many_arguments)]
    pub fn day_at(
        &self,
        lat: f64,
        lon: f64,
        t0: f64,
        t1: f64,
        detail: Detail,
        shelter: &Shelter,
        site: QuerySite,
    ) -> Result<DayAt, QueryError> {
        CataclysmWorld::check_point(lat, lon, t0)?;
        if !t1.is_finite() || t1 < t0 {
            return Err(qe("t1", "finite and >= t0"));
        }
        // Scale 1 covers both the exposure and a Near query; a Far query skips smaller chains.
        let chains = self.candidate_chains(lat, lon, t0, t1, 1, true, |_| true);
        let exposure = self.exposure_from(&chains, lat, lon, t0, t1, site, shelter);
        let min = detail_min_scale(detail);
        let acting = self.acting_from(
            chains.iter().filter(|c| c.scale >= min),
            lat,
            lon,
            t0,
            t1,
            site,
        );
        Ok(DayAt { exposure, acting })
    }

    /// \[NEW\] Every node that reaches a site inside [t0, t1], as the site meets it, in order of arrival.
    pub fn nodes_at(
        &self,
        lat: f64,
        lon: f64,
        t0: f64,
        t1: f64,
        site: QuerySite,
    ) -> Result<Vec<SiteNode>, QueryError> {
        CataclysmWorld::check_point(lat, lon, t0)?;
        if !t1.is_finite() || t1 < t0 {
            return Err(qe("t1", "finite and >= t0"));
        }
        let chains = self.candidate_chains(lat, lon, t0, t1, 1, true, |_| true);
        let mut out = Vec::new();
        for c in &chains {
            for n in c.nodes.iter().chain(c.aftershocks.iter()) {
                let (value, death, delay) =
                    field_at(&n.field, n.lat, n.lon, lat, lon, site, &self.planet);
                let (start, end) = (n.t_start + delay, n.t_end + delay);
                if start > t1 || end < t0 || !(value > 0.0 || death > 0.0) {
                    continue;
                }
                let dist_km = distance_km(n.lat, n.lon, lat, lon, self.planet.radius_km);
                out.push(SiteNode {
                    node: n.id.clone(),
                    event: n.event,
                    kind: n.kind,
                    channel: n.channel,
                    start,
                    end,
                    value,
                    death,
                    dist_km,
                    field: n.field.clone(),
                });
            }
        }
        out.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.node.cmp(&b.node)));
        Ok(out)
    }

    /// \[NEW\] Events of `kind` from t0 on whose sign can be noticed at a point some time in [t0, t1], in order
    /// of time.
    pub fn coming(
        &self,
        lat: f64,
        lon: f64,
        t0: f64,
        t1: f64,
        kind: Kind,
        sign: Sign,
    ) -> Result<Vec<Coming>, QueryError> {
        CataclysmWorld::check_point(lat, lon, t0)?;
        if !t1.is_finite() || t1 < t0 {
            return Err(qe("t1", "finite and >= t0"));
        }
        // as in `signs`
        let lead = max_lead(kind) * if kind == Kind::Volcano { 13.0 } else { 1.0 };
        let mut evs = Vec::new();
        for ti in (0..self.tiers.len()).filter(|&ti| self.tiers[ti].kind == kind) {
            self.tier_events(ti, t0, t1 + lead, &mut evs, false);
        }
        evs.extend(
            self.fixed
                .iter()
                .filter(|e| e.kind == kind && e.t >= t0)
                .cloned(),
        );
        let mut out = Vec::new();
        for e in evs.iter().filter(|e| !e.deflected) {
            let dist_km = distance_km(e.lat, e.lon, lat, lon, self.planet.radius_km);
            let seen = e
                .precursors
                .iter()
                .filter(|p| {
                    p.sign == sign && p.lead_years > 0.0 && p.radius_km.is_none_or(|r| dist_km <= r)
                })
                .max_by(|a, b| a.lead_years.total_cmp(&b.lead_years));
            if let Some(p) = seen.filter(|p| e.t - p.lead_years <= t1) {
                out.push(Coming {
                    event: e.id,
                    t: e.t,
                    lead_years: p.lead_years,
                    dist_km,
                });
            }
        }
        out.sort_by(|a, b| a.t.total_cmp(&b.t).then(a.event.cmp(&b.event)));
        Ok(out)
    }

    /// \[NEW\] What the cataclysms of [t0, t1] do to the people and the harvest of many points: events of scale 3
    /// and up. The dead of a Famine node are left out: a country starves by its harvest. Refugees count once,
    /// when they set out.
    pub fn year_shocks(
        &self,
        points: &[(f64, f64)],
        t0: f64,
        t1: f64,
    ) -> Result<Vec<YearShock>, QueryError> {
        if !t1.is_finite() || !(t1 > t0) {
            return Err(qe("t1", "finite and > t0"));
        }
        for (lat, lon) in points {
            CataclysmWorld::check_point(*lat, *lon, t0)?;
        }
        let near = |ev: &Event| points.iter().any(|(la, lo)| self.may_reach(ev, *la, *lo));
        let chains = self.chains_where(t0, t1, detail_min_scale(Detail::Far), |_| true, &near);
        Ok(points
            .iter()
            .map(|(la, lo)| self.shock_at(&chains, *la, *lo, t0, t1))
            .collect())
    }

    fn shock_at(&self, chains: &[Arc<Chain>], lat: f64, lon: f64, t0: f64, t1: f64) -> YearShock {
        let site = self.default_site(lat, lon);
        let toll: f64 = self
            .exposure_from(chains, lat, lon, t0, t1, site, &Shelter::default())
            .iter()
            .filter(|x| x.kind != NodeKind::Famine)
            .map(|x| x.integrated_hazard)
            .sum();
        let (mut crops, mut stay, mut collapse) = (0.0f64, 1.0f64, false);
        for c in chains {
            let fled = c.nodes.iter().any(|n| n.kind == NodeKind::Refugees);
            let mut moved = 0.0f64;
            for n in &c.nodes {
                let (v, death, delay) =
                    field_at(&n.field, n.lat, n.lon, lat, lon, site, &self.planet);
                if !(v > 0.0 || death > 0.0) {
                    continue;
                }
                let (start, peak, end) = (n.t_start + delay, n.t_peak + delay, n.t_end + delay);
                let (a, b) = (start.max(t0), end.min(t1));
                if b > a
                    && (n.kind == NodeKind::CropFailure || n.channel == HazardChannel::CropFailure)
                {
                    let here = if n.peak > 0.0 {
                        (v / n.peak).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    crops = crops.max(
                        n.losses.crops.max(n.peak)
                            * here
                            * envelope(0.5 * (a + b), start, peak, end)
                            * (b - a)
                            / (t1 - t0),
                    );
                }
                if !(t0 <= start && start < t1) {
                    continue;
                }
                // The Refugees node already holds what its physical nodes drove out.
                if !fled || matches!(n.kind, NodeKind::Refugees | NodeKind::War) {
                    let d = distance_km(n.lat, n.lon, lat, lon, self.planet.radius_km);
                    moved = moved.max(
                        n.losses.displaced
                            * chain::damage_weight(&n.field, v, n.peak, d, &self.planet),
                    );
                }
                collapse |= n.kind == NodeKind::StateCollapse;
            }
            stay *= 1.0 - moved.clamp(0.0, 1.0);
        }
        YearShock {
            crops: crops.min(1.0),
            deaths: 1.0 - exp(-toll),
            displaced: 1.0 - stay,
            collapse,
        }
    }

    /// [NEW] Nodes acting at a point at any instant of `[t0, t1]` (requests/we-sim.md 21, 25:
    /// a node shorter than the sampling step, or one that cannot kill, is not missed). Each
    /// node's `level` is its highest level inside the window, at the instant of the window
    /// nearest its peak; rates as in `hazard`. Sorted like `Hazard::active`.
    pub fn acting(
        &self,
        lat: f64,
        lon: f64,
        t0: f64,
        t1: f64,
        detail: Detail,
        site: Option<QuerySite>,
    ) -> Result<Vec<ActiveNode>, QueryError> {
        CataclysmWorld::check_point(lat, lon, t0)?;
        if !t1.is_finite() || t1 < t0 {
            return Err(qe("t1", "finite and >= t0"));
        }
        let site = site.unwrap_or_else(|| self.default_site(lat, lon));
        let chains =
            self.candidate_chains(lat, lon, t0, t1, detail_min_scale(detail), true, |_| true);
        Ok(self.acting_from(chains.iter(), lat, lon, t0, t1, site))
    }

    fn acting_from<'c>(
        &self,
        chains: impl Iterator<Item = &'c Arc<Chain>>,
        lat: f64,
        lon: f64,
        t0: f64,
        t1: f64,
        site: QuerySite,
    ) -> Vec<ActiveNode> {
        let mut active = Vec::new();
        for c in chains {
            for n in c.nodes.iter().chain(c.aftershocks.iter()) {
                let (value, death, delay) =
                    field_at(&n.field, n.lat, n.lon, lat, lon, site, &self.planet);
                let (start, peak, end) = (n.t_start + delay, n.t_peak + delay, n.t_end + delay);
                let (lo, hi) = (t0.max(start), t1.min(end));
                if !(lo <= hi) || !(value > 0.0 || death > 0.0) {
                    continue;
                }
                let t = peak.clamp(lo, hi);
                let w = envelope(t, start, peak, end);
                let share = death.clamp(0.0, 1.0 - 1e-12);
                let rate = -ln(1.0 - share) / (end - start).max(HOUR_YEARS);
                active.push(ActiveNode {
                    node: n.id.clone(),
                    kind: n.kind,
                    channel: n.channel,
                    start,
                    level: value * w,
                    death_share: death,
                    death_rate_per_year: rate,
                });
            }
        }
        active.sort_by(|a, b| {
            b.death_rate_per_year
                .total_cmp(&a.death_rate_per_year)
                .then(a.node.cmp(&b.node))
        });
        active
    }

    #[allow(clippy::too_many_arguments)]
    fn exposure_from(
        &self,
        chains: &[Arc<Chain>],
        lat: f64,
        lon: f64,
        t0: f64,
        t1: f64,
        site: QuerySite,
        shelter: &Shelter,
    ) -> Vec<Exposure> {
        let mut out = Vec::new();
        for c in chains {
            for n in c.nodes.iter().chain(c.aftershocks.iter()) {
                let (value, death, delay) =
                    field_at(&n.field, n.lat, n.lon, lat, lon, site, &self.planet);
                let (start, end) = (n.t_start + delay, n.t_end + delay);
                let ov = t1.min(end) - t0.max(start);
                if !(ov >= 0.0) || !(value > 0.0 || death > 0.0) || !(death > 0.0) {
                    continue;
                }
                let share = death.clamp(0.0, 1.0 - 1e-12);
                let rate = -ln(1.0 - share) / (end - start).max(HOUR_YEARS) * shelter.of(n.channel);
                out.push(Exposure {
                    node: n.id.clone(),
                    kind: n.kind,
                    channel: n.channel,
                    start,
                    end,
                    integrated_hazard: rate * ov.max(0.0),
                });
            }
        }
        out.sort_by(|a, b| a.node.cmp(&b.node));
        out
    }

    /// [NEW] Node starts and ends in [t0, t1) at scale >= min_scale (for the world event log).
    pub fn node_transitions(
        &self,
        t0: f64,
        t1: f64,
        min_scale: u8,
    ) -> Result<Vec<NodeTransition>, QueryError> {
        if !t0.is_finite() || !t1.is_finite() || t1 < t0 {
            return Err(qe("t", "finite, t0 <= t1"));
        }
        let mut evs = Vec::new();
        for ti in 0..self.tiers.len() {
            let t = &self.tiers[ti];
            if t.scale >= min_scale {
                self.tier_events(ti, t0 - t.lookback, t1, &mut evs, true);
            }
        }
        for e in &self.fixed {
            if e.scale >= min_scale && e.t < t1 {
                evs.push(e.clone());
            }
        }
        let mut out = Vec::new();
        for ev in evs.iter().filter(|e| !e.deflected) {
            let c = self.chain_of(ev);
            if c.t_end < t0 {
                continue;
            }
            for n in &c.nodes {
                if n.t_start >= t0 && n.t_start < t1 {
                    out.push(NodeTransition::CataclysmNodeStarted {
                        event_id: n.event,
                        node_id: n.id.clone(),
                        kind: n.kind,
                        channel: n.channel,
                        t: n.t_start,
                        lat: n.lat,
                        lon: n.lon,
                        field: n.field.clone(),
                        pop_share: n.pop_share,
                        losses: n.losses,
                    });
                }
                if n.t_end >= t0 && n.t_end < t1 {
                    out.push(NodeTransition::CataclysmNodeEnded {
                        event_id: n.event,
                        node_id: n.id.clone(),
                        kind: n.kind,
                        t: n.t_end,
                    });
                }
            }
        }
        out.sort_by(|a, b| {
            let key = |x: &NodeTransition| match x {
                NodeTransition::CataclysmNodeStarted { node_id, .. } => (node_id.clone(), 0u8),
                NodeTransition::CataclysmNodeEnded { node_id, .. } => (node_id.clone(), 1u8),
            };
            a.t().total_cmp(&b.t()).then(key(a).cmp(&key(b)))
        });
        Ok(out)
    }

    /// Coarse, ambiguous signs at a point (p5 3.11).
    pub fn signs(&self, lat: f64, lon: f64, t: f64) -> Result<Vec<SignReading>, QueryError> {
        CataclysmWorld::check_point(lat, lon, t)?;
        let mut found: BTreeMap<Sign, f64> = BTreeMap::new();
        let mut evs = Vec::new();
        for ti in 0..self.tiers.len() {
            let k = self.tiers[ti].kind;
            let lead = max_lead(k) * if k == Kind::Volcano { 13.0 } else { 1.0 };
            if lead <= 0.0 {
                continue;
            }
            self.tier_events(ti, t, t + lead, &mut evs, false);
        }
        evs.extend(self.fixed.iter().filter(|e| e.t >= t).cloned());
        evs.extend(self.ice_events(t, t + 200.0, false));
        for ev in &evs {
            let ahead = ev.t - t;
            for p in &ev.precursors {
                if !(0.0..=p.lead_years).contains(&ahead) || !(p.lead_years > 0.0) {
                    continue;
                }
                let space = match p.radius_km {
                    Some(r) => {
                        let d = distance_km(ev.lat, ev.lon, lat, lon, self.planet.radius_km);
                        if d > r {
                            continue;
                        }
                        1.0 - 0.6 * d / r
                    }
                    None => 1.0,
                };
                let level = p.strength * space * (1.0 - 0.7 * ahead / p.lead_years);
                let e = found.entry(p.sign).or_insert(0.0);
                *e = e.max(level);
            }
        }
        let cell = ((lat / 5.0).floor() as i64, (lon / 5.0).floor() as i64);
        let month = (12.0 * t).floor() as i64;
        for (sign, chance) in FALSE_SIGNS {
            let mut r = self
                .root
                .sub(("noise", sign.code(), cell.0, cell.1, month))
                .seq();
            if r.unit() < chance {
                let lvl = 0.15 + 0.5 * r.unit();
                let e = found.entry(sign).or_insert(0.0);
                *e = e.max(lvl);
            }
        }
        let week = (52.0 * t).floor() as i64;
        let mut out = Vec::new();
        for (sign, level) in found {
            if !(level > 0.0) {
                continue;
            }
            let noisy = level
                * self
                    .root
                    .sub(("blur", sign.code(), cell.0, cell.1, week))
                    .range_f64(0u8, 0.6, 1.4);
            let i = ((noisy * 5.0).floor() as i64).clamp(0, 4) as usize;
            out.push(SignReading {
                sign,
                strength: SIGN_LEVELS[i],
            });
        }
        Ok(out)
    }

    /// Cheap summary of a long span (p5 3.12); min_scale None = automatic.
    pub fn skip(&self, t0: f64, t1: f64, min_scale: Option<u8>) -> Result<SkipSummary, QueryError> {
        if !t0.is_finite() || !t1.is_finite() || t1 < t0 {
            return Err(qe("t", "finite, t0 <= t1"));
        }
        let auto = min_scale.is_none();
        let scale = match min_scale {
            Some(s) => s.clamp(1, 5),
            None => (1..=5u8)
                .find(|&s| self.expected_count(t0, t1, s) <= SKIP_BUDGET)
                .unwrap_or(5),
        };
        let evs = self.events(
            t0,
            t1,
            EventFilter {
                min_scale: scale,
                kinds: None,
                limit: f64::INFINITY,
            },
        )?;
        let mut by_kind = BTreeMap::new();
        let (mut total, mut over, mut count) = (0.0, 0usize, 0usize);
        let mut worst: Option<Worst> = None;
        for ev in evs.iter().filter(|e| e.kind != Kind::IceAge) {
            count += 1;
            *by_kind.entry(ev.kind).or_insert(0usize) += 1;
            let d = self.chain_of(ev).world_losses.deaths;
            total += d;
            if d >= 0.01 {
                over += 1;
            }
            let better = match &worst {
                None => true,
                Some(w) => d > w.deaths || (d == w.deaths && ev.id > w.id),
            };
            if better {
                worst = Some(Worst {
                    id: ev.id,
                    kind: ev.kind,
                    t: ev.t,
                    deaths: d,
                });
            }
        }
        let span = t1 - t0;
        Ok(SkipSummary {
            t0,
            t1,
            min_scale: scale,
            auto_scale: auto,
            count,
            by_kind,
            worst,
            expected_below: self.expected_count(t0, t1, 1) - self.expected_count(t0, t1, scale),
            mean_annual_deaths: if span > 0.0 { total / span } else { 0.0 },
            events_over_1pct: over,
        })
    }

    /// Largest look-back of any tier, years.
    pub fn max_lookback(&self) -> f64 {
        self.max_lookback
    }
}

/// [NEW] (p5 8.8) Planetary defence: a detected impactor with enough warning is deflected with the
/// epoch's probability (post-filter; the schedule is unchanged).
fn deflect(root: Stream, tech: &[TechEpoch], ev: &mut Event) {
    if ev.kind != Kind::Impact {
        return;
    }
    let epoch = tech_at(tech, ev.t);
    if !(epoch.deflection > 0.0) {
        return;
    }
    let seen = ev
        .precursors
        .iter()
        .any(|p| p.sign == Sign::SkyAnomaly && p.lead_years >= epoch.deflection_lead_years);
    if seen && root.sub(("deflect", ev.id.to_string())).unit(0u8) < epoch.deflection {
        ev.deflected = true;
    }
}

/// Convert an engine instant to cataclysm years (Julian years since the epoch origin, C4).
pub fn years_of(epoch: &we_core::time::Epoch, at: we_core::time::Instant) -> f64 {
    epoch.julian_years(at)
}

/// Daily death risk from an hourly rate helper: 1 - exp(-rate dt).
pub fn risk_of(rate_per_year: f64, dt_years: f64) -> f64 {
    1.0 - exp(-rate_per_year.max(0.0) * dt_years.max(0.0))
}

/// [NEW] (p5 8.10) Upper bound on how long after its start a drawn event of `kind` can still act
/// somewhere on a planet of radius `radius_km`: chain tail plus the slowest arrival delay.
pub fn effective_tail_years(kind: Kind, radius_km: f64) -> f64 {
    let base = super::tiers::CHAIN_TAIL_YEARS;
    match kind {
        Kind::Pandemic | Kind::EngineeredEpidemic => {
            base + we_core::math::PI * radius_km / super::fill::MIN_SPREAD_KM_YR
                + super::fill::MAX_EPIDEMIC_YEARS
        }
        _ => base,
    }
}
