//! Data model of the cataclysm subsystem (p5 section 2).

use crate::physics::quake::BoundaryKind;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

/// The 14 kinds of cataclysm.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Earthquake,
    Volcano,
    Impact,
    Flare,
    Supernova,
    IceAge,
    Drought,
    Greenhouse,
    Pandemic,
    CropBlight,
    NuclearWar,
    ReactorAccident,
    EngineeredEpidemic,
    StationFall,
}

impl Kind {
    pub const ALL: [Kind; 14] = [
        Kind::Earthquake,
        Kind::Volcano,
        Kind::Impact,
        Kind::Flare,
        Kind::Supernova,
        Kind::IceAge,
        Kind::Drought,
        Kind::Greenhouse,
        Kind::Pandemic,
        Kind::CropBlight,
        Kind::NuclearWar,
        Kind::ReactorAccident,
        Kind::EngineeredEpidemic,
        Kind::StationFall,
    ];
    /// Stable snake_case name.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Earthquake => "earthquake",
            Kind::Volcano => "volcano",
            Kind::Impact => "impact",
            Kind::Flare => "flare",
            Kind::Supernova => "supernova",
            Kind::IceAge => "ice_age",
            Kind::Drought => "drought",
            Kind::Greenhouse => "greenhouse",
            Kind::Pandemic => "pandemic",
            Kind::CropBlight => "crop_blight",
            Kind::NuclearWar => "nuclear_war",
            Kind::ReactorAccident => "reactor_accident",
            Kind::EngineeredEpidemic => "engineered_epidemic",
            Kind::StationFall => "station_fall",
        }
    }
    pub fn from_name(s: &str) -> Option<Kind> {
        Kind::ALL.iter().copied().find(|k| k.name() == s)
    }
    /// Stable code used in RNG keys.
    pub fn code(self) -> u64 {
        self as u64
    }
    /// Technogenic kinds come from tech epochs.
    pub fn is_tech(self) -> bool {
        matches!(
            self,
            Kind::NuclearWar | Kind::ReactorAccident | Kind::EngineeredEpidemic | Kind::StationFall
        )
    }
    /// Tier key prefix: two letters for natural kinds; first two + last two letters for technogenic
    /// kinds (p5 3.3).
    pub fn prefix(self) -> &'static str {
        match self {
            Kind::Earthquake => "eq",
            Kind::Volcano => "vo",
            Kind::Impact => "im",
            Kind::Flare => "fl",
            Kind::Supernova => "sn",
            Kind::IceAge => "ice",
            Kind::Drought => "dr",
            Kind::Greenhouse => "gh",
            Kind::Pandemic => "pa",
            Kind::CropBlight => "bl",
            Kind::NuclearWar => "nuar",
            Kind::ReactorAccident => "rent",
            Kind::EngineeredEpidemic => "enic",
            Kind::StationFall => "stll",
        }
    }
    fn from_prefix(s: &str) -> Option<Kind> {
        Kind::ALL.iter().copied().find(|k| k.prefix() == s)
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Key of a tier: kind, band index and, for technogenic tiers, the start of its epoch (so a new
/// future epoch never changes past events).
#[derive(Copy, Clone, Debug)]
pub struct TierKey {
    pub kind: Kind,
    pub band: u8,
    pub epoch_t0: Option<f64>,
}

impl TierKey {
    pub fn natural(kind: Kind, band: u8) -> TierKey {
        TierKey {
            kind,
            band,
            epoch_t0: None,
        }
    }
    /// Parts absorbed into RNG keys.
    pub fn key_part(&self) -> (u64, u64, Option<we_core::rng::F64Bits>) {
        (
            self.kind.code(),
            u64::from(self.band),
            self.epoch_t0.map(we_core::rng::F64Bits),
        )
    }
}

impl PartialEq for TierKey {
    fn eq(&self, o: &TierKey) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for TierKey {}
impl PartialOrd for TierKey {
    fn partial_cmp(&self, o: &TierKey) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for TierKey {
    fn cmp(&self, o: &TierKey) -> Ordering {
        self.kind.cmp(&o.kind).then(self.band.cmp(&o.band)).then(
            match (self.epoch_t0, o.epoch_t0) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
                (Some(a), Some(b)) => a.total_cmp(&b),
            },
        )
    }
}

impl fmt::Display for TierKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.kind.prefix(), self.band)?;
        if let Some(t0) = self.epoch_t0 {
            write!(f, "_t{t0:?}")?;
        }
        Ok(())
    }
}

impl FromStr for TierKey {
    type Err = String;
    fn from_str(s: &str) -> Result<TierKey, String> {
        let (head, epoch) = match s.split_once("_t") {
            Some((h, e)) => (
                h,
                Some(
                    e.parse::<f64>()
                        .map_err(|_| format!("bad epoch in tier key {s}"))?,
                ),
            ),
            None => (s, None),
        };
        let split = head
            .find(|c: char| c.is_ascii_digit())
            .ok_or_else(|| format!("bad tier key {s}"))?;
        let kind = Kind::from_prefix(&head[..split]).ok_or_else(|| format!("bad tier kind {s}"))?;
        let band = head[split..]
            .parse::<u8>()
            .map_err(|_| format!("bad band {s}"))?;
        Ok(TierKey {
            kind,
            band,
            epoch_t0: epoch,
        })
    }
}

impl Serialize for TierKey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}
impl<'de> Deserialize<'de> for TierKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<TierKey, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Typed event id (p5 5): string forms `{tier}@{bucket}#{i}`, `F{i}:{kind}`, `ice@{i}`, and the
/// [NEW] injected stellar events `S{i}:supernova`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EventId {
    Tier { tier: TierKey, bucket: i64, i: u32 },
    Forced { i: u32, kind: Kind },
    Ice(i64),
    Stellar(u32),
}

impl fmt::Display for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EventId::Tier { tier, bucket, i } => write!(f, "{tier}@{bucket}#{i}"),
            EventId::Forced { i, kind } => write!(f, "F{i}:{kind}"),
            EventId::Ice(i) => write!(f, "ice@{i}"),
            EventId::Stellar(i) => write!(f, "S{i}:supernova"),
        }
    }
}

impl FromStr for EventId {
    type Err = String;
    fn from_str(s: &str) -> Result<EventId, String> {
        if let Some(rest) = s.strip_prefix("ice@") {
            return rest
                .parse::<i64>()
                .map(EventId::Ice)
                .map_err(|_| format!("bad id {s}"));
        }
        if let Some(rest) = s.strip_prefix('F') {
            if let Some((i, k)) = rest.split_once(':') {
                let i = i.parse::<u32>().map_err(|_| format!("bad id {s}"))?;
                let kind = Kind::from_name(k).ok_or_else(|| format!("bad kind in id {s}"))?;
                return Ok(EventId::Forced { i, kind });
            }
        }
        if let Some(rest) = s.strip_prefix('S') {
            if let Some((i, "supernova")) = rest.split_once(':') {
                return i
                    .parse::<u32>()
                    .map(EventId::Stellar)
                    .map_err(|_| format!("bad id {s}"));
            }
        }
        let (tier, rest) = s.split_once('@').ok_or_else(|| format!("bad id {s}"))?;
        let (bucket, i) = rest.split_once('#').ok_or_else(|| format!("bad id {s}"))?;
        Ok(EventId::Tier {
            tier: tier.parse()?,
            bucket: bucket.parse().map_err(|_| format!("bad bucket {s}"))?,
            i: i.parse().map_err(|_| format!("bad index {s}"))?,
        })
    }
}

impl Serialize for EventId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}
impl<'de> Deserialize<'de> for EventId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<EventId, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Which schedule an event came from.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TierRef {
    Tier,
    Forced,
    Orbital,
    /// [NEW] Injected from the stellar subsystem (ARCHITECTURE.md 12 #6).
    Stellar,
}

/// Impactor body.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Impactor {
    Comet,
    Iron,
    Stone,
}

impl Impactor {
    pub fn name(self) -> &'static str {
        match self {
            Impactor::Comet => "comet",
            Impactor::Iron => "iron",
            Impactor::Stone => "stone",
        }
    }
    pub fn from_name(s: &str) -> Option<Impactor> {
        [Impactor::Comet, Impactor::Iron, Impactor::Stone]
            .into_iter()
            .find(|b| b.name() == s)
    }
}

/// Physical parameters per kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventParams {
    Earthquake {
        mw: f64,
        boundary: BoundaryKind,
        depth_km: f64,
        offshore: bool,
        thrust: bool,
        rupture_km: f64,
        slip_m: f64,
        energy_j: f64,
    },
    Volcano {
        vei: f64,
        volume_km3: f64,
        so2_mt: f64,
        supervolcano: bool,
    },
    Impact {
        diameter_km: f64,
        body: Impactor,
        density: f64,
        velocity_km_s: f64,
        angle_deg: f64,
        ocean: bool,
        airburst: bool,
        energy_j: f64,
        energy_mt: f64,
        transient_km: f64,
        burst_km: f64,
        crater_km: f64,
    },
    Flare {
        energy_j: f64,
    },
    Supernova {
        distance_pc: f64,
        ozone_loss: f64,
        dose_gy: f64,
        radiation_death: f64,
    },
    IceAge {
        cooling_k: f64,
        duration_years: f64,
    },
    Drought {
        deficit: f64,
        duration_years: f64,
        radius_km: f64,
    },
    CropBlight {
        loss: f64,
        duration_years: f64,
        radius_km: f64,
    },
    Greenhouse {
        gtc: f64,
        warming_k: f64,
        forcing_w_m2: f64,
        runaway: bool,
        runaway_margin_w_m2: f64,
        duration_years: f64,
        runaway_warming_k: Option<f64>,
        runaway_onset_years: Option<f64>,
    },
    Pandemic {
        r0: f64,
        attack: f64,
        ifr: f64,
        mortality: f64,
        speed_km_yr: f64,
        duration_years: f64,
    },
    EngineeredEpidemic {
        severity: f64,
        r0: f64,
        attack: f64,
        ifr: f64,
        mortality: f64,
        speed_km_yr: f64,
        duration_years: f64,
    },
    NuclearWar {
        share_used: f64,
        warheads_used: u32,
        warhead_kt: f64,
        total_mt: f64,
        targets: Vec<(f64, f64)>,
        soot_tg: f64,
        strikes_per_target: u32,
    },
    ReactorAccident {
        severity: f64,
        exclusion_km: f64,
        contamination_km: f64,
    },
    StationFall {
        severity: f64,
        mass_t: f64,
        energy_j: f64,
        surviving_t: f64,
        footprint_km: f64,
    },
}

impl EventParams {
    /// Duration parameter, years, where the kind has one.
    pub fn duration_years(&self) -> Option<f64> {
        match self {
            EventParams::IceAge { duration_years, .. }
            | EventParams::Drought { duration_years, .. }
            | EventParams::CropBlight { duration_years, .. }
            | EventParams::Greenhouse { duration_years, .. }
            | EventParams::Pandemic { duration_years, .. }
            | EventParams::EngineeredEpidemic { duration_years, .. } => Some(*duration_years),
            _ => None,
        }
    }
}

/// Observable signs (precursors and false alarms). Deliberately ambiguous: each is shared by two or
/// more kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sign {
    GroundTremor,
    WellWaterChange,
    GroundSwell,
    SkyAnomaly,
    UnusualSeasons,
    PoorFields,
    RumorsOfSickness,
    PoliticalTension,
    OfficialWarnings,
}

impl Sign {
    pub const ALL: [Sign; 9] = [
        Sign::GroundTremor,
        Sign::WellWaterChange,
        Sign::GroundSwell,
        Sign::SkyAnomaly,
        Sign::UnusualSeasons,
        Sign::PoorFields,
        Sign::RumorsOfSickness,
        Sign::PoliticalTension,
        Sign::OfficialWarnings,
    ];
    pub fn code(self) -> u64 {
        self as u64
    }
}

/// One precursor of an event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Precursor {
    pub sign: Sign,
    pub lead_years: f64,
    /// None = whole planet.
    pub radius_km: Option<f64>,
    /// Effective reliability.
    pub strength: f64,
}

/// One scheduled, forced, orbital or injected event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: EventId,
    pub kind: Kind,
    pub tier: TierRef,
    /// Severity class 1..=5.
    pub scale: u8,
    /// Years since world start.
    pub t: f64,
    pub source: String,
    pub lat: f64,
    pub lon: f64,
    pub params: EventParams,
    pub precursors: Vec<Precursor>,
    /// [NEW] (p5 8.8) Deflected by planetary defence: no chain, no hazard; the schedule is unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deflected: bool,
    /// Years a hazard query must look back for this event (hidden from outputs).
    #[serde(skip)]
    pub(crate) lookback: f64,
}

/// Hazard channels (C7: renamed from p5 `Channel`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HazardChannel {
    Shaking,
    Wave,
    Ash,
    Blast,
    Radiation,
    Uv,
    Cold,
    Drought,
    CropFailure,
    Heat,
    Disease,
    Debris,
    Cooling,
    Hunger,
    Displacement,
    War,
    StateCollapse,
    KnowledgeLoss,
    ColdBaseline,
}

/// Node kinds: every event kind plus the consequence stages.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Earthquake,
    Volcano,
    Impact,
    Flare,
    Supernova,
    IceAge,
    Drought,
    Greenhouse,
    Pandemic,
    CropBlight,
    NuclearWar,
    ReactorAccident,
    EngineeredEpidemic,
    StationFall,
    Tsunami,
    DustVeil,
    CropFailure,
    Famine,
    Refugees,
    War,
    StateCollapse,
    KnowledgeLoss,
    RunawayGreenhouse,
    /// [NEW] (p5 8.9) Aftershock of an earthquake.
    Aftershock,
}

impl NodeKind {
    pub fn of(k: Kind) -> NodeKind {
        match k {
            Kind::Earthquake => NodeKind::Earthquake,
            Kind::Volcano => NodeKind::Volcano,
            Kind::Impact => NodeKind::Impact,
            Kind::Flare => NodeKind::Flare,
            Kind::Supernova => NodeKind::Supernova,
            Kind::IceAge => NodeKind::IceAge,
            Kind::Drought => NodeKind::Drought,
            Kind::Greenhouse => NodeKind::Greenhouse,
            Kind::Pandemic => NodeKind::Pandemic,
            Kind::CropBlight => NodeKind::CropBlight,
            Kind::NuclearWar => NodeKind::NuclearWar,
            Kind::ReactorAccident => NodeKind::ReactorAccident,
            Kind::EngineeredEpidemic => NodeKind::EngineeredEpidemic,
            Kind::StationFall => NodeKind::StationFall,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            NodeKind::Tsunami => "tsunami",
            NodeKind::DustVeil => "dust_veil",
            NodeKind::CropFailure => "crop_failure",
            NodeKind::Famine => "famine",
            NodeKind::Refugees => "refugees",
            NodeKind::War => "war",
            NodeKind::StateCollapse => "state_collapse",
            NodeKind::KnowledgeLoss => "knowledge_loss",
            NodeKind::RunawayGreenhouse => "runaway_greenhouse",
            NodeKind::Aftershock => "aftershock",
            other => Kind::ALL
                .iter()
                .copied()
                .find(|k| NodeKind::of(*k) == other)
                .map(|k| k.name())
                .unwrap_or("unknown"),
        }
    }
    /// Social stages (p5 8.2): emergent in a living society, abstract otherwise.
    pub fn is_social(self) -> bool {
        matches!(
            self,
            NodeKind::Refugees | NodeKind::War | NodeKind::StateCollapse | NodeKind::KnowledgeLoss
        )
    }
}

/// Spatial field of a node (p5 2.6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Field {
    Global {
        peak: f64,
        death: f64,
    },
    /// Gaussian exp(-(d/r)^2), cut at 2.5 r.
    Radial {
        r_km: f64,
        peak: f64,
        death: f64,
    },
    /// Global, arrival delay d/speed.
    Spread {
        peak: f64,
        death: f64,
        speed_km_yr: f64,
    },
    Mmi {
        mw: f64,
        rupture_km: f64,
        r_eq_km: f64,
        standoff_km: f64,
        depth_km: f64,
    },
    WaveQuake {
        mw: f64,
        deep_m: f64,
    },
    WaveImpact {
        transient_km: f64,
        deep_m: f64,
    },
    Ash {
        volume_km3: f64,
    },
    Blast {
        yield_kt: f64,
        height_km: f64,
    },
    Targets {
        targets: Vec<(f64, f64)>,
        yield_kt: f64,
        strikes: u32,
    },
}

impl Field {
    pub fn is_compact(&self) -> bool {
        matches!(
            self,
            Field::Mmi { .. }
                | Field::Ash { .. }
                | Field::Blast { .. }
                | Field::Radial { .. }
                | Field::Targets { .. }
        )
    }
    pub fn is_global(&self) -> bool {
        matches!(self, Field::Global { .. } | Field::Spread { .. })
    }
}

/// Loss shares 0..1.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Losses {
    pub deaths: f64,
    pub displaced: f64,
    pub crops: f64,
    pub infrastructure: f64,
    pub knowledge: f64,
}

impl Losses {
    pub fn all(&self) -> [f64; 5] {
        [
            self.deaths,
            self.displaced,
            self.crops,
            self.infrastructure,
            self.knowledge,
        ]
    }
}

/// One stage of a chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChainNode {
    /// `{event}/{node_kind}` (aftershocks: `{event}/aftershock{k}`).
    pub id: String,
    pub kind: NodeKind,
    pub event: EventId,
    pub cause: Option<String>,
    pub t_start: f64,
    pub t_peak: f64,
    pub t_end: f64,
    pub lat: f64,
    pub lon: f64,
    pub channel: HazardChannel,
    pub peak: f64,
    pub field: Field,
    pub pop_share: f64,
    pub losses: Losses,
}

/// A causal chain of one event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chain {
    pub event: EventId,
    pub kind: Kind,
    pub t: f64,
    pub scale: u8,
    pub lat: f64,
    pub lon: f64,
    pub stages: Vec<NodeKind>,
    pub nodes: Vec<ChainNode>,
    /// [NEW] Aftershock nodes (p5 8.9): part of point hazard, not of world losses or stages.
    pub aftershocks: Vec<ChainNode>,
    pub precursors: Vec<Precursor>,
    pub world_losses: Losses,
    pub t_end: f64,
    /// [NEW] (p5 7.3) Latest time any node can still act anywhere (includes arrival delays).
    pub t_end_effective: f64,
}

/// Query detail.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    /// Scale >= 1.
    Near,
    /// Scale >= 3.
    Far,
}

/// A place for point queries.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuerySite {
    pub coast_km: f64,
    pub elev_m: f64,
}

/// One node acting at a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActiveNode {
    pub node: String,
    pub kind: NodeKind,
    pub channel: HazardChannel,
    /// \[NEW\] Arrival at the point, Julian years since the epoch.
    pub start: f64,
    pub level: f64,
    pub death_share: f64,
    pub death_rate_per_year: f64,
}

/// \[NEW\] A node as one site meets it.
#[derive(Clone, Debug, PartialEq)]
pub struct SiteNode {
    pub node: String,
    pub event: EventId,
    pub kind: NodeKind,
    pub channel: HazardChannel,
    /// Arrival and end at the site, Julian years since the epoch.
    pub start: f64,
    pub end: f64,
    /// Field value and death share at the site.
    pub value: f64,
    pub death: f64,
    pub dist_km: f64,
    pub field: Field,
}

/// \[NEW\] An event still to come whose sign can be noticed at a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coming {
    pub event: EventId,
    /// When it happens, Julian years since the epoch.
    pub t: f64,
    /// How long before it the sign shows, years.
    pub lead_years: f64,
    pub dist_km: f64,
}

/// \[NEW\] What the cataclysms of a time window do to one point, at the level of a population.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct YearShock {
    /// Share of the harvest of the window lost.
    pub crops: f64,
    /// Share of the people who die in the window, those of a famine left out.
    pub deaths: f64,
    /// Share of the people driven out in the window.
    pub displaced: f64,
    /// The state falls in the window.
    pub collapse: bool,
}

/// Glacial baseline.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    pub glacial_index: f64,
    /// <= 0.
    pub temp_anomaly_k: f64,
    pub sea_level_m: f64,
    pub glacial: bool,
}

/// Point hazard (p5 3.10). Population-level rates only: never an individual's fate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hazard {
    pub t: f64,
    pub lat: f64,
    pub lon: f64,
    pub detail: Detail,
    pub site: QuerySite,
    pub channels: BTreeMap<HazardChannel, f64>,
    pub death_rate_per_year: f64,
    pub death_risk_per_day: f64,
    pub by_cause: BTreeMap<NodeKind, f64>,
    pub active: Vec<ActiveNode>,
    pub baseline: Baseline,
}

/// One observed sign: no kind, time or place of the cause.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignReading {
    pub sign: Sign,
    /// One of 0.2, 0.4, 0.6, 0.8, 1.0.
    pub strength: f64,
}

/// The worst event of a skipped span.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Worst {
    pub id: EventId,
    pub kind: Kind,
    pub t: f64,
    pub deaths: f64,
}

/// Cheap summary of a long span (p5 3.12).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkipSummary {
    pub t0: f64,
    pub t1: f64,
    pub min_scale: u8,
    pub auto_scale: bool,
    pub count: usize,
    pub by_kind: BTreeMap<Kind, usize>,
    pub worst: Option<Worst>,
    pub expected_below: f64,
    pub mean_annual_deaths: f64,
    pub events_over_1pct: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_round_trip() {
        let ids = [
            EventId::Tier {
                tier: TierKey::natural(Kind::Earthquake, 0),
                bucket: -3,
                i: 7,
            },
            EventId::Tier {
                tier: TierKey {
                    kind: Kind::NuclearWar,
                    band: 1,
                    epoch_t0: Some(0.0),
                },
                bucket: 12,
                i: 0,
            },
            EventId::Forced {
                i: 2,
                kind: Kind::CropBlight,
            },
            EventId::Ice(-5),
            EventId::Stellar(3),
        ];
        for id in ids {
            let s = id.to_string();
            assert_eq!(s.parse::<EventId>().unwrap(), id, "{s}");
        }
        assert_eq!(ids[1].to_string(), "nuar1_t0.0@12#0");
        assert_eq!(ids[0].to_string(), "eq0@-3#7");
    }
}
