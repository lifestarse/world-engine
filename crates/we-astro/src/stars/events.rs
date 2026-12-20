//! Deterministic transients of one galaxy (p1 3.5), queried over any time interval.
//!
//! Each kind is a time-dependent Poisson process. The disk is cut into fixed tiles of equal
//! expected share in galactic coordinates (finer for frequent kinds). Time maps to the cumulative
//! expected count, and each unit cell of a tile is filled from a keyed draw of (kind, beam, tile,
//! cell). The events belong to the galaxy, not to the observer: a query never depends on earlier
//! queries, the observer or the radius, and adjacent intervals add up exactly.

use super::config::{FlashModel, Observer};
use super::galaxy::Galaxy;
use super::population::{surface_fraction, Imf, Population, BD_COLLISION_RATE};
use super::radiation::{radiation_raw, PlanetShield, RadiationReport, Severity};
use super::stellar::{black_hole_state, hawking_lifetime_raw};
use super::consts::M_MAX;
use crate::domains;
use crate::error::{non_negative, positive, AstroError, AstroResult};
use crate::util::{bisect_right, next_down_positive, pow10, LN_10};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::math;
use we_core::rng::Stream;

/// Outer edge of the disk tiling, pc.
pub const DISK_EDGE_PC: f64 = 30000.0;
/// Work cap: unit cells visited per query.
pub const MAX_CELLS: i64 = 4_000_000;
/// Expected-event budget of the severe search.
pub const SEVERE_LIMIT: usize = 200_000;
/// Off-axis share of the hard energy of beamed kinds.
pub const UNBEAMED_FRACTION: f64 = 1e-4;
/// Interstellar extinction, mag/pc, capped.
pub const EXTINCTION_MAG_PER_PC: f64 = 0.001;
pub const EXTINCTION_MAX_MAG: f64 = 30.0;

/// The twelve kinds, in alphabetical order (Python iterates sorted names; derived Ord matches).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    BinaryBlackHoleMerger,
    BlackHoleFinalFlash,
    BlackHoleNeutronStarMerger,
    BrownDwarfCollision,
    CentralBlackHoleFinalFlash,
    CoreCollapseSupernova,
    DirectCollapse,
    LongGammaRayBurst,
    ShortGammaRayBurst,
    TidalDisruption,
    TypeIaSupernova,
    WhiteDwarfCollision,
}

/// Read-only properties of a kind (p1 3.5.1).
#[derive(Copy, Clone, Debug, PartialEq, Serialize)]
pub struct KindMeta {
    /// Mean absolute V magnitude at peak; >= 90 = not optical.
    pub mv: f64,
    pub scatter: f64,
    /// Hard (gamma/X) energy toward a beamed observer, isotropic equivalent, erg.
    pub hard_erg: f64,
    pub cr_erg: f64,
    pub duration_s: f64,
    /// Fraction of events beamed at a given observer.
    pub beam: f64,
    /// Vertical scale height of the progenitors, pc; 0 = at the galactic centre.
    pub h_pc: f64,
    pub fade_mag_per_day: f64,
}

const fn meta(mv: f64, scatter: f64, hard_erg: f64, cr_erg: f64, duration_s: f64, beam: f64, h_pc: f64, fade: f64) -> KindMeta {
    KindMeta { mv, scatter, hard_erg, cr_erg, duration_s, beam, h_pc, fade_mag_per_day: fade }
}

impl EventKind {
    pub const ALL: [EventKind; 12] = [
        EventKind::BinaryBlackHoleMerger,
        EventKind::BlackHoleFinalFlash,
        EventKind::BlackHoleNeutronStarMerger,
        EventKind::BrownDwarfCollision,
        EventKind::CentralBlackHoleFinalFlash,
        EventKind::CoreCollapseSupernova,
        EventKind::DirectCollapse,
        EventKind::LongGammaRayBurst,
        EventKind::ShortGammaRayBurst,
        EventKind::TidalDisruption,
        EventKind::TypeIaSupernova,
        EventKind::WhiteDwarfCollision,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            EventKind::BinaryBlackHoleMerger => "binary_black_hole_merger",
            EventKind::BlackHoleFinalFlash => "black_hole_final_flash",
            EventKind::BlackHoleNeutronStarMerger => "black_hole_neutron_star_merger",
            EventKind::BrownDwarfCollision => "brown_dwarf_collision",
            EventKind::CentralBlackHoleFinalFlash => "central_black_hole_final_flash",
            EventKind::CoreCollapseSupernova => "core_collapse_supernova",
            EventKind::DirectCollapse => "direct_collapse",
            EventKind::LongGammaRayBurst => "long_gamma_ray_burst",
            EventKind::ShortGammaRayBurst => "short_gamma_ray_burst",
            EventKind::TidalDisruption => "tidal_disruption",
            EventKind::TypeIaSupernova => "type_ia_supernova",
            EventKind::WhiteDwarfCollision => "white_dwarf_collision",
        }
    }

    pub fn from_name(s: &str) -> AstroResult<EventKind> {
        EventKind::ALL.iter().copied().find(|k| k.name() == s).ok_or_else(|| AstroError::UnknownKind(s.to_string()))
    }

    /// KINDS table (p1 3.5.1).
    pub fn meta(self) -> KindMeta {
        match self {
            EventKind::CoreCollapseSupernova => meta(-17.5, 1.0, 2e47, 1e50, 8.6e6, 1.0, 100.0, 0.012),
            EventKind::TypeIaSupernova => meta(-19.3, 0.3, 3e47, 1e50, 3.0e6, 1.0, 300.0, 0.03),
            EventKind::LongGammaRayBurst => meta(-21.0, 1.0, 5e52, 1e50, 30.0, 0.005, 100.0, 0.2),
            EventKind::ShortGammaRayBurst => meta(-16.0, 1.0, 1e51, 0.0, 0.5, 0.02, 300.0, 0.5),
            EventKind::BlackHoleNeutronStarMerger => meta(-15.0, 1.0, 1e50, 0.0, 1.0, 0.02, 300.0, 0.5),
            EventKind::BinaryBlackHoleMerger => meta(99.0, 0.0, 0.0, 0.0, 0.2, 1.0, 300.0, 0.0),
            EventKind::TidalDisruption => meta(-20.0, 0.7, 1e50, 0.0, 1e7, 1.0, 0.0, 0.02),
            EventKind::BrownDwarfCollision => meta(9.0, 1.0, 1e36, 0.0, 1e10, 1.0, 300.0, 0.0),
            EventKind::WhiteDwarfCollision => meta(-19.0, 0.5, 3e47, 1e50, 3e6, 1.0, 300.0, 0.03),
            EventKind::BlackHoleFinalFlash => meta(30.0, 0.0, 1e29, 0.0, 1.0, 1.0, 300.0, 10.0),
            EventKind::CentralBlackHoleFinalFlash => meta(30.0, 0.0, 1e29, 0.0, 1.0, 1.0, 0.0, 10.0),
            EventKind::DirectCollapse => meta(99.0, 0.0, 0.0, 0.0, 1.0, 1.0, 60.0, 0.0),
        }
    }

    /// Optical kinds (mv < 90).
    pub fn is_optical(self) -> bool {
        self.meta().mv < 90.0
    }
}

/// Independent sub-processes: events beamed at the planet (`b`) and beamed elsewhere (`u`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Beam {
    Beamed,
    Unbeamed,
}

impl Beam {
    pub fn tag(self) -> &'static str {
        match self {
            Beam::Beamed => "b",
            Beam::Unbeamed => "u",
        }
    }
}

/// The streams of a kind with their shares.
pub fn streams(kind: EventKind) -> Vec<(Beam, f64)> {
    let beam = kind.meta().beam;
    if beam >= 1.0 {
        vec![(Beam::Beamed, 1.0)]
    } else if beam <= 0.0 {
        vec![(Beam::Unbeamed, 1.0)]
    } else {
        vec![(Beam::Beamed, beam), (Beam::Unbeamed, 1.0 - beam)]
    }
}

/// Stable event identity "{kind}:{stream}:{tile}:{cell}:{j}" or "{kind}:0" for the scheduled flash.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EventId(pub String);

impl EventId {
    pub fn sampled(kind: EventKind, beam: Beam, tile: u32, cell: i64, j: u32) -> EventId {
        EventId(format!("{}:{}:{}:{}:{}", kind.name(), beam.tag(), tile, cell, j))
    }
    pub fn scheduled(kind: EventKind) -> EventId {
        EventId(format!("{}:0", kind.name()))
    }
    /// The kind named in the id.
    pub fn kind(&self) -> Option<EventKind> {
        self.0.split(':').next().and_then(|k| EventKind::from_name(k).ok())
    }
}

impl core::fmt::Display for EventId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One transient.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransientEvent {
    pub id: EventId,
    pub kind: EventKind,
    pub t_yr: f64,
    /// >= 1e-3 pc.
    pub distance_pc: f64,
    /// Galactic longitude from the observer (0 = toward the centre).
    pub lon_deg: f64,
    pub lat_deg: f64,
    pub absolute_mag: Option<f64>,
    pub apparent_mag: Option<f64>,
    /// apparent <= 6.
    pub naked_eye: bool,
    /// apparent <= -4.
    pub visible_by_day: bool,
    pub fade_mag_per_day: f64,
    pub radiation: RadiationReport,
}

/// Query of [`Galaxy::events_between`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EventQuery {
    /// None = unlimited.
    pub max_distance_pc: Option<f64>,
    /// None = all kinds.
    pub kinds: Option<Vec<EventKind>>,
    /// Expected-event budget; nearest tiles first when exceeded.
    pub limit: usize,
    pub observer: Observer,
    pub planet: PlanetShield,
}

impl Default for EventQuery {
    fn default() -> EventQuery {
        EventQuery { max_distance_pc: None, kinds: None, limit: 2000, observer: Observer::default(), planet: PlanetShield::default() }
    }
}

/// Result of [`Galaxy::events_between`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventBatch {
    pub t0_yr: f64,
    pub t1_yr: f64,
    /// Sorted by (t, id).
    pub events: Vec<TransientEvent>,
    pub expected_in_galaxy: BTreeMap<EventKind, f64>,
    /// No plan was skipped.
    pub complete: bool,
    pub not_sampled_expected: BTreeMap<EventKind, f64>,
}

/// Result of [`Galaxy::severe_events_between`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SevereBatch {
    pub events: Vec<TransientEvent>,
    pub complete: bool,
    pub not_sampled_expected: BTreeMap<EventKind, f64>,
    /// Beamed danger radius per kind, pc.
    pub radius_pc: BTreeMap<EventKind, f64>,
}

// ---------------------------------------------------------------------------------------- tables

/// Cumulative expected count per kind on a fixed log-time grid (p1 3.5.2).
#[derive(Clone, Debug)]
pub struct RateTable {
    pub log_t: Vec<f64>,
    pub cum: Vec<Vec<f64>>,
}

const DTD_MAX: f64 = 1e13;
const LGRB_PER_CC: f64 = 5e-4;
const TDE_RATE_NOW: f64 = 3e-5;
const WD_COLLISION_RATE: f64 = 3e-12;

fn dtd(kind: EventKind) -> Option<(f64, f64)> {
    match kind {
        EventKind::TypeIaSupernova => Some((1.3e-3, 4e7)),
        EventKind::ShortGammaRayBurst => Some((3e-6, 3e7)),
        EventKind::BlackHoleNeutronStarMerger => Some((1e-6, 3e7)),
        EventKind::BinaryBlackHoleMerger => Some((5e-7, 5e7)),
        _ => None,
    }
}

fn dtd_rate(pop: &Population, t: f64, number: f64, tmin: f64, t_now: f64) -> f64 {
    if t <= tmin {
        return 0.0;
    }
    let amp = number / math::ln(t_now / tmin);
    let top = t.min(DTD_MAX);
    let steps = 40;
    let ratio = math::powf(top / tmin, 1.0 / steps as f64);
    let (mut a, mut out) = (tmin, 0.0);
    for _ in 0..steps {
        let b = a * ratio;
        let dm = pop.formed_between(t - b, t - a);
        if dm > 0.0 {
            out += amp * dm * math::ln(b / a) / (b - a);
        }
        a = b;
    }
    out
}

fn lognormal_rate(t: f64, total: f64, center: f64, sigma: f64) -> f64 {
    let x = (math::log10(t) - center) / sigma;
    if x.abs() > 8.0 {
        return 0.0;
    }
    total * math::exp(-0.5 * x * x) / (sigma * math::SQRT_2PI) / (t * LN_10)
}

struct RateCtx {
    cc_per_msun: f64,
    collapse_per_msun: f64,
    massive_per_msun: f64,
    now_mass: f64,
    bh_total: f64,
    t_now: f64,
}

fn rate(pop: &Population, ctx: &RateCtx, kind: EventKind, t: f64) -> f64 {
    match kind {
        EventKind::CoreCollapseSupernova => ctx.cc_per_msun * pop.sfr(t),
        EventKind::LongGammaRayBurst => LGRB_PER_CC * ctx.massive_per_msun * pop.sfr(t),
        EventKind::DirectCollapse => ctx.collapse_per_msun * pop.sfr(t),
        EventKind::CentralBlackHoleFinalFlash => 0.0,
        EventKind::TypeIaSupernova
        | EventKind::ShortGammaRayBurst
        | EventKind::BlackHoleNeutronStarMerger
        | EventKind::BinaryBlackHoleMerger => {
            if t > 1e15 {
                return 0.0;
            }
            let (n, tmin) = dtd(kind).unwrap_or((0.0, 1.0));
            dtd_rate(pop, t, n, tmin, ctx.t_now)
        }
        EventKind::TidalDisruption => {
            if t > 1e15 {
                return 0.0;
            }
            TDE_RATE_NOW * pop.formed_between((t - 5e12).max(1.0), t) / ctx.now_mass
        }
        EventKind::BrownDwarfCollision => {
            if t > 1e9 {
                BD_COLLISION_RATE * pop.bound_fraction(t)
            } else {
                0.0
            }
        }
        EventKind::WhiteDwarfCollision => {
            if t > 1e9 {
                WD_COLLISION_RATE * pop.bound_fraction(t)
            } else {
                0.0
            }
        }
        EventKind::BlackHoleFinalFlash => match pop.cfg.flash_model {
            FlashModel::Lognormal10 => {
                lognormal_rate(t, ctx.bh_total, math::log10(hawking_lifetime_raw(10.0)), 0.35)
            }
            FlashModel::RemnantBins => {
                let mut out = 0.0;
                for b in &pop.remnant_bins {
                    if b.kind == super::stellar::RemnantKind::BlackHole {
                        out += lognormal_rate(t, b.per_msun * pop.formed_total, b.log_end, b.log_sigma.max(super::population::BH_FLASH_MIN_SIGMA_DEX));
                    }
                }
                out
            }
        },
    }
}

impl RateTable {
    pub fn new(pop: &Population) -> RateTable {
        let mut log_t: Vec<f64> = (0..451).map(|i| 7.0 + 0.02 * i as f64).collect();
        log_t.extend((1..951).map(|i| 16.0 + 0.1 * i as f64));
        let t_now = super::cosmology::t_now();
        let ctx = RateCtx {
            cc_per_msun: Imf::number(8.0, 40.0),
            collapse_per_msun: Imf::number(40.0, M_MAX),
            massive_per_msun: Imf::number(8.0, M_MAX),
            now_mass: pop.formed_between((t_now - 5e12).max(1.0), t_now).max(1e-30),
            bh_total: Imf::number(25.0, M_MAX) * pop.formed_total,
            t_now,
        };
        let times: Vec<f64> = log_t.iter().map(|&x| pow10(x)).collect();
        let mut cum = Vec::with_capacity(EventKind::ALL.len());
        for kind in EventKind::ALL {
            let values: Vec<f64> = times.iter().map(|&t| rate(pop, &ctx, kind, t) * t).collect();
            let mut out = vec![0.0; times.len()];
            for i in 1..times.len() {
                out[i] = out[i - 1] + 0.5 * (values[i - 1] + values[i]) * math::ln(times[i] / times[i - 1]);
            }
            cum.push(out);
        }
        RateTable { log_t, cum }
    }

    /// Expected events of a kind in the galaxy before t.
    pub fn expected_before(&self, kind: EventKind, t: f64) -> f64 {
        let c = &self.cum[kind.index()];
        if t <= 1e7 {
            return 0.0;
        }
        let x = math::log10(t);
        let n = self.log_t.len();
        if x >= self.log_t[n - 1] {
            return c[n - 1];
        }
        let i = bisect_right(&self.log_t, x).saturating_sub(1).min(n - 2);
        let f = (x - self.log_t[i]) / (self.log_t[i + 1] - self.log_t[i]);
        c[i] + f * (c[i + 1] - c[i])
    }

    /// Inverse of `expected_before`.
    pub fn time_of(&self, kind: EventKind, v: f64) -> f64 {
        let c = &self.cum[kind.index()];
        let n = c.len();
        let i = bisect_right(c, v).saturating_sub(1).min(n - 2);
        let span = c[i + 1] - c[i];
        let f = if span > 0.0 { (v - c[i]) / span } else { 0.0 };
        pow10(self.log_t[i] + f * (self.log_t[i + 1] - self.log_t[i]))
    }

    /// Mean rate (events/yr) from a central difference of the cumulative table.
    pub fn rate(&self, kind: EventKind, t: f64) -> f64 {
        let d = (t * 1e-3).max(1.0);
        (self.expected_before(kind, t + d) - self.expected_before(kind, t - d)) / (2.0 * d)
    }

    /// Expected events of a kind over all time.
    pub fn total(&self, kind: EventKind) -> f64 {
        let c = &self.cum[kind.index()];
        c[c.len() - 1]
    }
}

/// Radial CDF of a truncated exponential disk (6000 intervals).
#[derive(Clone, Debug)]
pub struct DiskTable {
    pub rd: f64,
    pub radii: Vec<f64>,
    pub cdf: Vec<f64>,
}

impl DiskTable {
    pub fn new(rd: f64) -> DiskTable {
        let r_max = DISK_EDGE_PC.max(10.0 * rd);
        let n = 6000;
        let radii: Vec<f64> = (0..=n).map(|i| r_max * i as f64 / n as f64).collect();
        let top = 1.0 - (1.0 + r_max / rd) * math::exp(-r_max / rd);
        let mut cdf: Vec<f64> = radii.iter().map(|&r| (1.0 - (1.0 + r / rd) * math::exp(-r / rd)) / top).collect();
        cdf[n] = 1.0;
        DiskTable { rd, radii, cdf }
    }

    pub fn radius_at(&self, u: f64) -> f64 {
        let n = self.cdf.len();
        let i = bisect_right(&self.cdf, u).saturating_sub(1).min(n - 2);
        let span = self.cdf[i + 1] - self.cdf[i];
        let f = if span > 0.0 { (u - self.cdf[i]) / span } else { 0.0 };
        self.radii[i] + f * (self.radii[i + 1] - self.radii[i])
    }

    /// Lower bound of the in-plane distance from the observer to every tile.
    pub fn tile_distances(&self, r0: f64, phi0: f64, side: usize) -> Vec<f64> {
        let edges: Vec<f64> = (0..=side).map(|i| self.radius_at(i as f64 / side as f64)).collect();
        let step = math::TAU / side as f64;
        let mut out = Vec::with_capacity(side * side);
        for ir in 0..side {
            let (lo, hi) = (edges[ir], edges[ir + 1]);
            for ip in 0..side {
                let mid = (ip as f64 + 0.5) * step;
                let mut delta = (crate::util::wrap_2pi(phi0 - mid + math::PI) - math::PI).abs();
                delta = (delta - 0.5 * step).max(0.0);
                let rc = (r0 * math::cos(delta)).max(lo).min(hi);
                out.push(math::sqrt((r0 * r0 + rc * rc - 2.0 * r0 * rc * math::cos(delta)).max(0.0)));
            }
        }
        out
    }
}

/// Tiles per side of a kind from its all-time expected count.
pub fn tile_side(total: f64) -> usize {
    if total < 1e5 {
        8
    } else if total < 1e7 {
        16
    } else {
        64
    }
}

/// Poisson(1) CDF for k = 0..13.
fn poisson_one() -> [f64; 14] {
    let mut out = [0.0; 14];
    let mut acc = 0.0;
    let mut term = math::exp(-1.0);
    for (k, slot) in out.iter_mut().enumerate() {
        acc += term;
        *slot = acc;
        term /= (k + 1) as f64;
    }
    out
}

struct Place {
    dist: f64,
    lon: f64,
    lat: f64,
}

#[allow(clippy::too_many_arguments)]
fn place(u_r: f64, u_phi: f64, u_z: f64, tile: usize, side: usize, h: f64, obs: (f64, f64, f64), disk: &DiskTable) -> Place {
    let (r0, phi0, z0) = obs;
    let (r, phi, z) = if h <= 0.0 {
        (0.0, 0.0, 0.0)
    } else {
        let (ir, ip) = (tile / side, tile % side);
        let r = disk.radius_at((ir as f64 + u_r) / side as f64);
        let phi = math::TAU * (ip as f64 + u_phi) / side as f64;
        let sign = if u_z >= 0.5 { 1.0 } else { -1.0 };
        // B9: distinct name for the z sign; two-sided exponential of scale h.
        let z = sign * (-h * math::ln((1.0 - 2.0 * (u_z - 0.5).abs()).max(1e-300)));
        (r, phi, z)
    };
    let dx = r * math::cos(phi) - r0 * math::cos(phi0);
    let dy = r * math::sin(phi) - r0 * math::sin(phi0);
    let dz = z - z0;
    let dist = math::sqrt(dx * dx + dy * dy + dz * dz).max(1e-3);
    let toward = math::atan2(-math::sin(phi0), -math::cos(phi0));
    let lon = crate::util::wrap_360(math::to_deg(math::atan2(dy, dx) - toward));
    let lat = math::to_deg(math::asin((dz / dist).clamp(-1.0, 1.0)));
    Place { dist, lon, lat }
}

#[allow(clippy::too_many_arguments)]
fn build_event(id: EventId, kind: EventKind, t: f64, p: &Place, u_mag: f64, beamed: bool, planet: &PlanetShield) -> TransientEvent {
    let m = kind.meta();
    let g = math::norm_inv(u_mag.clamp(1e-12, 1.0 - 1e-12));
    let mv = if m.mv < 90.0 { Some(m.mv + m.scatter * g) } else { None };
    let ext = (EXTINCTION_MAG_PER_PC * p.dist).min(EXTINCTION_MAX_MAG);
    let apparent = mv.map(|mv| mv + 5.0 * math::log10(p.dist.max(1e-3) / 10.0) + ext);
    let hard = if beamed { m.hard_erg } else { m.hard_erg * UNBEAMED_FRACTION };
    let mut rad = radiation_raw(hard, m.cr_erg, p.dist, m.duration_s, true, planet);
    rad.beamed_at_planet = beamed;
    TransientEvent {
        id,
        kind,
        t_yr: t,
        distance_pc: p.dist,
        lon_deg: p.lon,
        lat_deg: p.lat,
        absolute_mag: mv,
        apparent_mag: apparent,
        naked_eye: apparent.is_some_and(|a| a <= 6.0),
        visible_by_day: apparent.is_some_and(|a| a <= -4.0),
        fade_mag_per_day: m.fade_mag_per_day,
        radiation: rad,
    }
}

struct Plan {
    near: f64,
    kind: EventKind,
    beam: Beam,
    tile: usize,
    a: f64,
    b: f64,
    frac: f64,
    wanted: f64,
    side: usize,
}

type Collected = (Vec<TransientEvent>, BTreeMap<EventKind, f64>, BTreeMap<EventKind, f64>);

impl Galaxy {
    /// Expected local mean rates per galaxy per year at cosmic time t.
    pub fn rates_at(&self, t: f64) -> AstroResult<BTreeMap<EventKind, f64>> {
        let t = positive("t_yr", t)?;
        Ok(EventKind::ALL.iter().map(|&k| (k, self.rates.rate(k, t))).collect())
    }

    /// Expected events of a kind in the galaxy in [t0, t1).
    pub fn expected_between(&self, kind: EventKind, t0: f64, t1: f64) -> f64 {
        (self.rates.expected_before(kind, t1) - self.rates.expected_before(kind, t0)).max(0.0)
    }

    /// Fraction of a galaxy's events of this kind within d pc of the observer (p1 3.5.3b).
    pub fn within_fraction(&self, d: f64, kind: EventKind, obs: &Observer) -> f64 {
        let h = kind.meta().h_pc;
        let r = obs.galactocentric_pc;
        if h <= 0.0 {
            return if d >= r { 1.0 } else { 0.0 };
        }
        let sf = surface_fraction(r, self.pop.cfg.disk_scale_length_pc);
        (sf * super::population::exponential_disk_volume(d, h)).min(1.0)
    }

    fn central_flash(&self, root: Stream, t0: f64, t1: f64, reach: f64, obs: (f64, f64, f64), planet: &PlanetShield) -> Vec<TransientEvent> {
        let kind = EventKind::CentralBlackHoleFinalFlash;
        let cfg = &self.pop.cfg;
        let end = match black_hole_state(cfg.central_black_hole_msun, 0.0, cfg.first_stars_yr) {
            Ok(bh) => bh.evaporation_end_yr,
            Err(_) => return Vec::new(),
        };
        if !(t0 <= end && end < t1) {
            return Vec::new();
        }
        let p = place(0.0, 0.0, 0.5, 0, 1, 0.0, obs, &self.disk);
        if p.dist > reach {
            return Vec::new();
        }
        let u = root.domain(domains::STARS_SCHEDULED).sub(kind.name()).unit_open_at0();
        vec![build_event(EventId::scheduled(kind), kind, end, &p, u, true, planet)]
    }

    #[allow(clippy::too_many_arguments)]
    fn collect(
        &self,
        root: Stream,
        t0: f64,
        t1: f64,
        reach: &dyn Fn(EventKind, Beam) -> f64,
        kinds: &[EventKind],
        limit: usize,
        obs: &Observer,
        planet: &PlanetShield,
    ) -> AstroResult<Collected> {
        let where_ = obs.xyz()?;
        let rd = self.pop.cfg.disk_scale_length_pc;
        let density = surface_fraction(where_.0, rd).max(1e-30);
        let mut plans: Vec<Plan> = Vec::new();
        let mut expected = BTreeMap::new();
        let mut skipped: BTreeMap<EventKind, f64> = BTreeMap::new();
        let mut out = Vec::new();
        for &kind in kinds {
            if kind == EventKind::CentralBlackHoleFinalFlash {
                // One scheduled event per galaxy: expected 1 if its time falls in [t0, t1) (p1 3.5.8).
                let in_window = black_hole_state(self.pop.cfg.central_black_hole_msun, 0.0, self.pop.cfg.first_stars_yr)
                    .map(|bh| t0 <= bh.evaporation_end_yr && bh.evaporation_end_yr < t1)
                    .unwrap_or(false);
                expected.insert(kind, if in_window { 1.0 } else { 0.0 });
                out.extend(self.central_flash(root, t0, t1, reach(kind, Beam::Beamed), where_, planet));
                continue;
            }
            let v0 = self.rates.expected_before(kind, t0);
            let v1 = self.rates.expected_before(kind, t1);
            expected.insert(kind, v1 - v0);
            if v1 <= v0 {
                continue;
            }
            let spatial = kind.meta().h_pc > 0.0;
            let side = if spatial { tile_side(self.rates.total(kind)) } else { 1 };
            let count = side * side;
            let distances = if spatial { self.disk.tile_distances(where_.0, where_.1, side) } else { vec![where_.0] };
            for (beam, share) in streams(kind) {
                let radius = reach(kind, beam);
                if radius <= 0.0 {
                    continue;
                }
                let frac = share / count as f64;
                let hits: Vec<(f64, usize)> =
                    distances.iter().enumerate().filter(|(_, &d)| d <= radius).map(|(i, &d)| (d, i)).collect();
                if hits.is_empty() {
                    continue;
                }
                let part = if spatial && radius.is_finite() {
                    (math::PI * radius * radius * density * count as f64 / hits.len() as f64).min(1.0)
                } else {
                    1.0
                };
                let (a, b) = (v0 * frac, v1 * frac);
                for (near, tile) in hits {
                    plans.push(Plan { near, kind, beam, tile, a, b, frac, wanted: (b - a) * part, side });
                }
            }
        }
        let total_wanted: f64 = plans.iter().map(|p| p.wanted).sum();
        if total_wanted > limit as f64 {
            plans.sort_by(|x, y| {
                x.near
                    .total_cmp(&y.near)
                    .then(x.kind.cmp(&y.kind))
                    .then(x.beam.cmp(&y.beam))
                    .then(x.tile.cmp(&y.tile))
            });
        }
        let poisson = poisson_one();
        let cell_dom = root.domain(domains::STARS_CELL);
        let event_dom = root.domain(domains::STARS_EVENT);
        let (mut budget, mut work) = (limit as f64, MAX_CELLS);
        for p in &plans {
            let first = p.a.floor() as i64;
            let last = p.b.ceil() as i64;
            let cells = last - first;
            if p.wanted > budget || cells > work {
                *skipped.entry(p.kind).or_insert(0.0) += p.wanted;
                continue;
            }
            budget -= p.wanted;
            work -= cells;
            let radius = reach(p.kind, p.beam);
            let h = p.kind.meta().h_pc;
            let key = (p.kind.name(), p.beam.tag(), p.tile as u64);
            let cells_stream = cell_dom.sub(key);
            let events_stream = event_dom.sub(key);
            for cell in first..last {
                let w = we_core::rng::unit_from_u64(cells_stream.u64_at(cell as u64));
                let n = bisect_right(&poisson, w);
                for j in 0..n {
                    let s = events_stream.sub((cell, j as u64));
                    let u: [f64; 5] = [s.unit_at(0), s.unit_at(1), s.unit_at(2), s.unit_at(3), s.unit_at(4)];
                    let pos = cell as f64 + u[0];
                    if !(p.a <= pos && pos < p.b) {
                        continue;
                    }
                    let pl = place(u[1], u[2], u[3], p.tile, p.side, h, where_, &self.disk);
                    if pl.dist > radius {
                        continue;
                    }
                    let t = self.rates.time_of(p.kind, pos / p.frac).max(t0).min(next_down_positive(t1));
                    let id = EventId::sampled(p.kind, p.beam, p.tile as u32, cell, j as u32);
                    out.push(build_event(id, p.kind, t, &pl, u[4], p.beam == Beam::Beamed, planet));
                }
            }
        }
        out.sort_by(|a, b| a.t_yr.total_cmp(&b.t_yr).then_with(|| a.id.cmp(&b.id)));
        Ok((out, expected, skipped))
    }

    fn prepare(&self, t0: f64, t1: f64) -> AstroResult<(f64, f64)> {
        let t0 = non_negative("t0_yr", t0)?;
        let t1 = non_negative("t1_yr", t1)?;
        if t0 > t1 {
            return Err(AstroError::BadParam("need 0 <= t0 <= t1"));
        }
        Ok((t0, t1))
    }

    /// All events in [t0, t1) within the distance, nearest tiles first when the limit is exceeded.
    /// `root` is the world stream (`Stream::root(seed)`); the galaxy's draws hang below it.
    pub fn events_between(&self, root: Stream, t0: f64, t1: f64, q: &EventQuery) -> AstroResult<EventBatch> {
        let (t0, t1) = self.prepare(t0, t1)?;
        let max_d = match q.max_distance_pc {
            None => f64::INFINITY,
            Some(d) => positive("max_distance_pc", d)?,
        };
        q.planet.validate()?;
        let mut kinds: Vec<EventKind> = q.kinds.clone().unwrap_or_else(|| EventKind::ALL.to_vec());
        kinds.sort();
        kinds.dedup();
        let (events, expected, skipped) =
            self.collect(root, t0, t1, &|_, _| max_d, &kinds, q.limit, &q.observer, &q.planet)?;
        Ok(EventBatch {
            t0_yr: t0,
            t1_yr: t1,
            events,
            expected_in_galaxy: expected,
            complete: skipped.is_empty(),
            not_sampled_expected: skipped,
        })
    }

    /// Largest distance at which this kind is still severe for the planet (60 geometric bisections).
    pub fn danger_radius_pc(&self, kind: EventKind, planet: &PlanetShield, beamed: bool) -> f64 {
        danger_radius_pc(kind, planet, beamed)
    }

    /// Every event in [t0, t1) severe for the planet, at whatever distance it happens.
    pub fn severe_events_between(&self, root: Stream, t0: f64, t1: f64, obs: &Observer, planet: &PlanetShield) -> AstroResult<SevereBatch> {
        self.severe_events_between_limit(root, t0, t1, obs, planet, SEVERE_LIMIT)
    }

    /// [`Galaxy::severe_events_between`] with an explicit budget.
    pub fn severe_events_between_limit(
        &self,
        root: Stream,
        t0: f64,
        t1: f64,
        obs: &Observer,
        planet: &PlanetShield,
        limit: usize,
    ) -> AstroResult<SevereBatch> {
        let (t0, t1) = self.prepare(t0, t1)?;
        planet.validate()?;
        let mut radii: BTreeMap<(EventKind, Beam), f64> = BTreeMap::new();
        for k in EventKind::ALL {
            radii.insert((k, Beam::Beamed), danger_radius_pc(k, planet, true));
            radii.insert((k, Beam::Unbeamed), danger_radius_pc(k, planet, false));
        }
        let reach = |k: EventKind, b: Beam| radii.get(&(k, b)).copied().unwrap_or(0.0);
        let (events, _, skipped) = self.collect(root, t0, t1, &reach, &EventKind::ALL, limit, obs, planet)?;
        Ok(SevereBatch {
            events: events.into_iter().filter(|e| e.radiation.severity.is_severe()).collect(),
            complete: skipped.is_empty(),
            not_sampled_expected: skipped,
            radius_pc: EventKind::ALL.iter().map(|&k| (k, reach(k, Beam::Beamed))).collect(),
        })
    }
}

/// Largest distance at which an event of this kind is still severe (>= Major) for the planet.
pub fn danger_radius_pc(kind: EventKind, planet: &PlanetShield, beamed: bool) -> f64 {
    let m = kind.meta();
    let hard = if beamed { m.hard_erg } else { m.hard_erg * UNBEAMED_FRACTION };
    let severe = |d: f64| radiation_raw(hard, m.cr_erg, d, m.duration_s, true, planet).severity >= Severity::Major;
    let (mut lo, mut hi) = (1e-3_f64, DISK_EDGE_PC * 3.0);
    if !severe(lo) {
        return 0.0;
    }
    if severe(hi) {
        return hi;
    }
    for _ in 0..60 {
        let mid = math::sqrt(lo * hi);
        if severe(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi
}

/// Helper: one open uniform from counter 0.
trait UnitOpen {
    fn unit_open_at0(self) -> f64;
}
impl UnitOpen for Stream {
    fn unit_open_at0(self) -> f64 {
        we_core::rng::unit_open_from_u64(self.u64_at(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stars::config::StarsConfig;
    use crate::stars::cosmology::t_now;
    use std::sync::Arc;
    use we_core::id::WorldSeed;

    fn galaxy() -> Arc<Galaxy> {
        Galaxy::new(StarsConfig::default()).unwrap()
    }
    fn root(s: u64) -> Stream {
        Stream::root(WorldSeed(s))
    }

    #[test]
    fn rates_today() {
        let g = galaxy();
        let r = g.rates_at(t_now()).unwrap();
        let within = |k: EventKind, lo: f64, hi: f64| {
            let v = r[&k];
            assert!(v > lo && v < hi, "{k:?} {v}");
        };
        within(EventKind::CoreCollapseSupernova, 0.008, 0.03);
        within(EventKind::TypeIaSupernova, 0.002, 0.01);
        within(EventKind::LongGammaRayBurst, 1e-6, 1e-4);
        within(EventKind::ShortGammaRayBurst, 3e-6, 5e-5);
        within(EventKind::TidalDisruption, 1e-5, 2e-4);
        assert!((r[&EventKind::CoreCollapseSupernova] / 0.01576 - 1.0).abs() < 0.03);
        assert!((r[&EventKind::DirectCollapse] / 1.82e-3 - 1.0).abs() < 0.03);
        assert_eq!(r[&EventKind::BlackHoleFinalFlash], 0.0);
        // p1 3.5.2 reference rates (defaults, today), held to 1%.
        for (k, want) in [
            (EventKind::TypeIaSupernova, 0.00416),
            (EventKind::LongGammaRayBurst, 8.79e-6),
            (EventKind::ShortGammaRayBurst, 9.39e-6),
            (EventKind::TidalDisruption, 2.96e-5),
            (EventKind::BinaryBlackHoleMerger, 1.63e-6),
            (EventKind::BlackHoleNeutronStarMerger, 3.13e-6),
            (EventKind::BrownDwarfCollision, 9.9e-12),
            (EventKind::WhiteDwarfCollision, 2.97e-12),
        ] {
            let v = r[&k];
            assert!((v / want - 1.0).abs() < 0.01, "{k:?} {v} vs {want}");
        }
        let share = r[&EventKind::DirectCollapse] / (r[&EventKind::DirectCollapse] + r[&EventKind::CoreCollapseSupernova]);
        let want = Imf::number(40.0, 150.0) / Imf::number(8.0, 150.0);
        assert!((share / want - 1.0).abs() < 0.01);
        // CC within 10 pc per Gyr.
        let f = g.within_fraction(10.0, EventKind::CoreCollapseSupernova, &Observer::default());
        let per_gyr = r[&EventKind::CoreCollapseSupernova] * 1e9 * f;
        assert!(per_gyr > 0.1 && per_gyr < 2.0, "{per_gyr}");
    }

    #[test]
    fn danger_radii() {
        let p = PlanetShield::default();
        let near = |k, b, want: f64, tol: f64| {
            let d = danger_radius_pc(k, &p, b);
            assert!((d / want - 1.0).abs() < tol, "{k:?} {b} {d}");
        };
        near(EventKind::CoreCollapseSupernova, true, 17.19, 0.01);
        near(EventKind::TypeIaSupernova, false, 17.19, 0.01);
        near(EventKind::LongGammaRayBurst, true, 6464.0, 0.01);
        near(EventKind::LongGammaRayBurst, false, 64.6, 0.01);
        near(EventKind::ShortGammaRayBurst, true, 914.0, 0.01);
        near(EventKind::TidalDisruption, true, 289.0, 0.01);
        assert_eq!(danger_radius_pc(EventKind::BinaryBlackHoleMerger, &p, true), 0.0);
    }

    #[test]
    fn determinism_additivity_and_counts() {
        let g = galaxy();
        let t0 = t_now();
        let q = EventQuery { limit: 20000, kinds: Some(vec![EventKind::CoreCollapseSupernova]), ..EventQuery::default() };
        let whole = g.events_between(root(3), t0, t0 + 2e5, &q).unwrap();
        assert!(whole.complete);
        let n = whole.events.len() as f64;
        let exp = whole.expected_in_galaxy[&EventKind::CoreCollapseSupernova];
        assert!((n - exp).abs() < 5.0 * exp.sqrt(), "{n} vs {exp}");
        // Order independence: an unrelated query first does not change the answer.
        let _ = g.events_between(root(9), 1e9, 2e9, &EventQuery::default()).unwrap();
        let again = g.events_between(root(3), t0, t0 + 2e5, &q).unwrap();
        assert_eq!(whole, again);
        // Exact interval additivity.
        let mid = t0 + 7.3e4;
        let left = g.events_between(root(3), t0, mid, &q).unwrap();
        let right = g.events_between(root(3), mid, t0 + 2e5, &q).unwrap();
        let mut ids: Vec<_> = left.events.iter().chain(right.events.iter()).map(|e| e.id.clone()).collect();
        ids.sort();
        let mut want: Vec<_> = whole.events.iter().map(|e| e.id.clone()).collect();
        want.sort();
        assert_eq!(ids, want);
        // Different seed, different ids.
        let other = g.events_between(root(4), t0, t0 + 2e5, &q).unwrap();
        assert_ne!(other.events.iter().map(|e| &e.id).collect::<Vec<_>>(), whole.events.iter().map(|e| &e.id).collect::<Vec<_>>());
        // Radius filter is a subset.
        let near = g.events_between(root(3), t0, t0 + 2e5, &EventQuery { max_distance_pc: Some(3000.0), ..q.clone() }).unwrap();
        assert!(near.events.iter().all(|e| e.distance_pc <= 3000.0 && whole.events.iter().any(|w| w.id == e.id)));
        assert!(near.events.len() < whole.events.len());
        for e in &whole.events {
            assert!(e.t_yr >= t0 && e.t_yr < t0 + 2e5);
            assert!(e.distance_pc >= 1e-3);
            assert!(serde_json::to_string(e).is_ok());
        }
    }

    #[test]
    fn events_belong_to_the_galaxy() {
        let g = galaxy();
        let t0 = t_now();
        let q = EventQuery { limit: 20000, kinds: Some(vec![EventKind::CoreCollapseSupernova]), ..EventQuery::default() };
        let a = g.events_between(root(5), t0, t0 + 5e4, &q).unwrap();
        let moved = EventQuery { observer: Observer { galactocentric_pc: 8001.0, ..Observer::default() }, ..q.clone() };
        let b = g.events_between(root(5), t0, t0 + 5e4, &moved).unwrap();
        let same = a
            .events
            .iter()
            .filter(|e| b.events.iter().any(|f| f.id == e.id && f.t_yr == e.t_yr && (f.distance_pc - e.distance_pc).abs() <= 1.0))
            .count();
        assert!(same as f64 > 0.9 * a.events.len() as f64, "{same} of {}", a.events.len());
        // An observer at 60 kpc sees every CC at >= 29999 pc.
        let far = EventQuery { observer: Observer { galactocentric_pc: 60000.0, ..Observer::default() }, ..q };
        let c = g.events_between(root(5), t0, t0 + 2e4, &far).unwrap();
        assert!(!c.events.is_empty());
        assert!(c.events.iter().all(|e| e.distance_pc >= 29999.0));
    }

    #[test]
    fn huge_skip_is_fast_and_incomplete() {
        let g = galaxy();
        let q = EventQuery { limit: 200, ..EventQuery::default() };
        let b = g.events_between(root(1), 1e9, 1e100, &q).unwrap();
        assert!(!b.complete);
        assert!(b.events.len() < 100_000);
    }

    #[test]
    fn severe_search_finds_distant_grbs_and_matches_direct_search() {
        let g = galaxy();
        let obs = Observer::default();
        let planet = PlanetShield::default();
        let mut far_grbs = 0;
        for s in 0..6 {
            let sev = g.severe_events_between(root(s), 5e9, 6e9, &obs, &planet).unwrap();
            assert!(sev.events.iter().all(|e| e.radiation.severity.is_severe()));
            far_grbs += sev.events.iter().filter(|e| e.kind == EventKind::LongGammaRayBurst && e.distance_pc > 300.0).count();
        }
        assert!(far_grbs > 5, "{far_grbs}");
        // Direct search of LGRBs to the beamed danger radius gives the same severe beamed set.
        let sev = g.severe_events_between(root(2), 5e9, 6e9, &obs, &planet).unwrap();
        let r = danger_radius_pc(EventKind::LongGammaRayBurst, &planet, true);
        let q = EventQuery { max_distance_pc: Some(r), kinds: Some(vec![EventKind::LongGammaRayBurst]), limit: SEVERE_LIMIT, ..EventQuery::default() };
        let direct = g.events_between(root(2), 5e9, 6e9, &q).unwrap();
        let a: Vec<_> = direct.events.iter().filter(|e| e.radiation.severity.is_severe() && e.radiation.beamed_at_planet).map(|e| e.id.clone()).collect();
        let b: Vec<_> = sev.events.iter().filter(|e| e.kind == EventKind::LongGammaRayBurst && e.radiation.beamed_at_planet).map(|e| e.id.clone()).collect();
        assert_eq!(a, b);
    }

    #[test]
    fn central_flash_is_scheduled_once() {
        let g = galaxy();
        let cfg = g.config();
        let end = black_hole_state(cfg.central_black_hole_msun, 0.0, cfg.first_stars_yr).unwrap().evaporation_end_yr;
        assert!(end > 1e86 && end < 1e88, "{end}");
        let q = EventQuery { kinds: Some(vec![EventKind::CentralBlackHoleFinalFlash]), ..EventQuery::default() };
        let b = g.events_between(root(1), end / 2.0, 2.0 * end, &q).unwrap();
        assert_eq!(b.events.len(), 1);
        assert_eq!(b.events[0].id.0, "central_black_hole_final_flash:0");
        assert!(g.events_between(root(1), 2.0 * end, 4.0 * end, &q).unwrap().events.is_empty());
    }

    #[test]
    fn bad_input() {
        let g = galaxy();
        assert!(g.events_between(root(1), 2.0, 1.0, &EventQuery::default()).is_err());
        assert!(g.events_between(root(1), f64::NAN, 1.0, &EventQuery::default()).is_err());
        assert!(g.events_between(root(1), -5.0, 1.0, &EventQuery::default()).is_err());
        assert!(EventKind::from_name("nova").is_err());
        assert_eq!(EventKind::from_name("tidal_disruption").unwrap(), EventKind::TidalDisruption);
        let id = EventId::sampled(EventKind::CoreCollapseSupernova, Beam::Beamed, 2154, 203176, 0);
        assert_eq!(id.to_string(), "core_collapse_supernova:b:2154:203176:0");
        assert_eq!(id.kind(), Some(EventKind::CoreCollapseSupernova));
    }

    #[test]
    fn flash_rate_and_census_agree() {
        let g = galaxy();
        // Integral of the flash rate over all time equals the number of stellar holes ever formed.
        let total = g.rates.total(EventKind::BlackHoleFinalFlash);
        let holes: f64 = g.pop.remnant_bins.iter().filter(|b| b.kind == super::super::stellar::RemnantKind::BlackHole).map(|b| b.per_msun * g.pop.formed_total).sum();
        assert!((total / holes - 1.0).abs() < 0.02, "{total} vs {holes}");
    }

    #[test]
    fn flash_count_tracks_census_evaporation_over_time() {
        let g = Galaxy::new(StarsConfig { flash_model: FlashModel::RemnantBins, ..StarsConfig::default() }).unwrap();
        let bins: Vec<_> = g.pop.remnant_bins.iter().filter(|b| b.kind == super::super::stellar::RemnantKind::BlackHole).collect();
        let holes: f64 = bins.iter().map(|b| b.per_msun * g.pop.formed_total).sum();
        for lt in [67.0, 68.0, 69.0, 69.5, 70.0, 71.0, 73.0] {
            let t = pow10(lt);
            let flashes = g.rates.expected_before(EventKind::BlackHoleFinalFlash, t);
            let gone: f64 = bins.iter().map(|b| b.per_msun * g.pop.formed_total * (1.0 - g.pop.bh_surviving(b, t))).sum();
            assert!((flashes - gone).abs() < 0.03 * holes, "t=1e{lt}: {flashes} flashes vs {gone} evaporated of {holes}");
        }
    }

    #[test]
    fn central_flash_has_expected_entry() {
        let g = galaxy();
        let cfg = g.config();
        let end = black_hole_state(cfg.central_black_hole_msun, 0.0, cfg.first_stars_yr).unwrap().evaporation_end_yr;
        let q = EventQuery { kinds: Some(vec![EventKind::CentralBlackHoleFinalFlash]), ..EventQuery::default() };
        let b = g.events_between(root(1), end / 2.0, 2.0 * end, &q).unwrap();
        assert_eq!(b.expected_in_galaxy[&EventKind::CentralBlackHoleFinalFlash], 1.0);
        let b = g.events_between(root(1), 1e9, 2e9, &q).unwrap();
        assert_eq!(b.expected_in_galaxy[&EventKind::CentralBlackHoleFinalFlash], 0.0);
    }
}
