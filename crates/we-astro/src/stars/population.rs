//! Galactic stellar population (p1 3.4): Kroupa IMF, Madau-Dickinson star-formation history
//! extended into the far future, photometry, the precomputed entry table and the census.
//! Nothing here depends on the order of queries; there are no caches.

use super::config::{FlashModel, StarsConfig};
use super::consts::*;
use super::cosmology::t_now;
use super::matter::MatterHistory;
use super::stellar::{
    black_hole_state, evaporation_start_raw, hawking_lifetime_raw, remnant_raw, schedule,
    spectral_class, stage_light, BhStatus, RemnantKind, SpectralClass, Stage,
};
use crate::error::{positive, AstroResult};
use crate::util::{bisect_right, pow10, LN_10};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::math;

/// [NEW] Floor on a black-hole bin's log10 evaporation-time spread (dex), shared by the census
/// survival fraction and the final-flash rate (p1 B6): the rate table is tabulated at 0.1 dex
/// above 1e16 yr, so narrower bins would be under-resolved. [unverified]
pub const BH_FLASH_MIN_SIGMA_DEX: f64 = 0.15;

/// Lower IMF mass (brown dwarfs from 0.01 Msun).
pub const M_BD: f64 = 0.01;
/// Mass below which local faint dwarfs are depleted.
pub const FAINT_STAR_MASS: f64 = 0.8;
/// Brown-dwarf collision rate per galaxy, /yr (Adams & Laughlin 1997).
pub const BD_COLLISION_RATE: f64 = 1e-11;
/// Hydrogen lifetime of a collision-lit star, yr.
pub const COLLISION_STAR_LIFE_YR: f64 = 6e12;
/// Absolute V magnitude of a collision-lit star.
pub const COLLISION_STAR_MV: f64 = 15.0;
const BINS: usize = 48;
const EVEN_EDGES: [f64; 4] = [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0];
const GIANT_EDGES: [f64; 5] = [0.0, 0.5, 0.9, 0.99, 1.0];
/// Cumulative-formation grid: log10 t from 7.5 to 16.0, step 0.005 (1701 nodes).
pub const GRID_LO: f64 = 7.5;
pub const GRID_HI: f64 = 16.0;
pub const GRID_STEP: f64 = 0.005;

/// Bolometric correction BC_V(Teff), linear in Teff, clamped (p1 3.4.3).
pub const BC_TABLE: [(f64, f64); 14] = [
    (2500.0, -5.5),
    (3000.0, -3.3),
    (3500.0, -1.6),
    (4000.0, -1.0),
    (4500.0, -0.6),
    (5000.0, -0.3),
    (5772.0, -0.07),
    (7000.0, 0.0),
    (10000.0, -0.4),
    (15000.0, -1.2),
    (20000.0, -2.0),
    (30000.0, -3.0),
    (40000.0, -3.7),
    (100000.0, -7.0),
];

pub fn bolometric_correction(teff: f64) -> f64 {
    let xs: Vec<f64> = BC_TABLE.iter().map(|p| p.0).collect();
    let ys: Vec<f64> = BC_TABLE.iter().map(|p| p.1).collect();
    math::interp_linear(&xs, &ys, teff)
}

/// M_V = 4.74 - 2.5 log10 L - BC(Teff); 99 if L <= 0.
pub fn absolute_v(lum: f64, teff: f64) -> f64 {
    if lum <= 0.0 {
        return 99.0;
    }
    4.74 - 2.5 * math::log10(lum) - bolometric_correction(teff)
}

/// Largest distance (pc) at which a star of absolute magnitude mv reaches the limit, with
/// extinction ext mag/pc; 36 geometric bisections on [1e-3, 1e6].
pub fn visibility_radius(mv: f64, limit: f64, ext_per_pc: f64) -> f64 {
    if mv >= 90.0 {
        return 0.0;
    }
    let (mut lo, mut hi) = (1e-3_f64, 1e6_f64);
    if mv + 5.0 * math::log10(lo / 10.0) > limit {
        return 0.0;
    }
    for _ in 0..36 {
        let mid = math::sqrt(lo * hi);
        if mv + 5.0 * math::log10(mid / 10.0) + ext_per_pc * mid <= limit {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Exact volume of a sphere of radius d clipped to the slab |z| < h.
pub fn slab_volume(d: f64, h: f64) -> f64 {
    if d <= h {
        4.0 / 3.0 * math::PI * d * d * d
    } else {
        2.0 * math::PI * h * (d * d - h * h / 3.0)
    }
}

/// \[NEW\] (B10) "effective volume" of a sphere of radius d in a two-sided exponential disk of
/// scale height h, density e^(-|z|/h)/(2h), observer in the midplane: count = surface density x this.
pub fn exponential_disk_volume(d: f64, h: f64) -> f64 {
    if h <= 0.0 {
        return 0.0;
    }
    let x = d / h;
    if x < 1e-3 {
        2.0 / 3.0 * math::PI * d * d * d / h
    } else {
        math::PI * h * h * (x * x - 2.0 + math::exp(-x) * (2.0 * x + 2.0))
    }
}

/// Share of an exponential disk per pc^2 at radius r: e^(-r/rd) / (2 pi rd^2).
pub fn surface_fraction(r: f64, rd: f64) -> f64 {
    math::exp(-r / rd) / (2.0 * math::PI * rd * rd)
}

/// Vertical scale height of stars of a mass, pc.
pub fn scale_height(m: f64) -> f64 {
    if m < 1.5 {
        300.0
    } else if m < 5.0 {
        150.0
    } else {
        60.0
    }
}

// --------------------------------------------------------------------------------------------- IMF

/// Kroupa (2001) IMF normalised to 1 Msun formed, brown dwarfs from 0.01 Msun.
pub struct Imf;

/// Segments (lo, hi, alpha, k): xi(m) = k m^-alpha, continuous at 0.08 and 0.5.
pub const IMF_SEGMENTS: [(f64, f64, f64, f64); 3] = [
    (M_BD, 0.08, 0.3, 1.0 / 0.08),
    (0.08, 0.5, 1.3, 1.0),
    (0.5, M_MAX, 2.3, 0.5),
];

fn moment(seg: (f64, f64, f64, f64), p: f64, a: f64, b: f64) -> f64 {
    let (_, _, alpha, k) = seg;
    let e = p + 1.0 - alpha;
    if e.abs() < 1e-12 {
        k * math::ln(b / a)
    } else {
        k * (math::powf(b, e) - math::powf(a, e)) / e
    }
}

impl Imf {
    /// Sum of the mass moments: 2.414248.
    pub fn mass_norm() -> f64 {
        IMF_SEGMENTS.iter().map(|&s| moment(s, 1.0, s.0, s.1)).sum()
    }
    /// Objects per solar mass formed over the whole IMF: 2.605701.
    pub fn objects_per_msun() -> f64 {
        Imf::number(M_BD, M_MAX)
    }
    fn integral(p: f64, a: f64, b: f64) -> f64 {
        let mut out = 0.0;
        for s in IMF_SEGMENTS {
            let lo = a.max(s.0);
            let hi = b.min(s.1);
            if hi > lo {
                out += moment(s, p, lo, hi);
            }
        }
        out / Imf::mass_norm()
    }
    /// Objects per solar mass formed with initial mass in [a, b].
    pub fn number(a: f64, b: f64) -> f64 {
        Imf::integral(0.0, a, b)
    }
    /// Solar masses per solar mass formed in [a, b].
    pub fn mass(a: f64, b: f64) -> f64 {
        Imf::integral(1.0, a, b)
    }
    /// Inverse-CDF mass for u in [0, 1), restricted to masses above lo.
    pub fn sample(u: f64, lo: f64) -> f64 {
        let norm = Imf::mass_norm();
        let base = Imf::number(M_BD, lo);
        let target = (base + u * (Imf::objects_per_msun() - base)) * norm;
        let mut run = 0.0;
        for (i, s) in IMF_SEGMENTS.iter().enumerate() {
            let part = moment(*s, 0.0, s.0, s.1);
            if target <= run + part || i == IMF_SEGMENTS.len() - 1 {
                let (_, _, alpha, k) = *s;
                let e = 1.0 - alpha;
                let val = math::powf(s.0, e) + (target - run) * e / k;
                return math::powf(val.max(1e-30), 1.0 / e).clamp(s.0, s.1);
            }
            run += part;
        }
        M_MAX
    }
}

// --------------------------------------------------------------------------------------- tables

/// One (mass bin, sub-span of a stage) of the precomputed population.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub age_lo: f64,
    pub age_hi: f64,
    pub per_msun: f64,
    pub m: f64,
    pub stage: Stage,
    pub lum: f64,
    pub teff: f64,
    pub mv: f64,
    pub h: f64,
    pub class: SpectralClass,
}

/// One mass bin's remnant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemnantBin {
    pub death_age: f64,
    pub per_msun: f64,
    pub kind: RemnantKind,
    pub mass: f64,
    /// Black-hole evaporation end, yr.
    pub end: Option<f64>,
    /// \[NEW\] log10 of the end time and its spread over the bin (dex), for the smooth flash law.
    pub log_end: f64,
    pub log_sigma: f64,
}

/// Precomputed tables of one configuration (Arc-shared through `Galaxy`).
#[derive(Clone, Debug)]
pub struct Population {
    pub cfg: StarsConfig,
    history: &'static MatterHistory,
    t_now: f64,
    pub log_t: Vec<f64>,
    pub formed: Vec<f64>,
    pub formed_total: f64,
    pub entries: Vec<Entry>,
    pub remnant_bins: Vec<RemnantBin>,
    pub present_v: f64,
}

impl Population {
    pub fn new(cfg: StarsConfig) -> AstroResult<Population> {
        let n = math::round_half_even((GRID_HI - GRID_LO) / GRID_STEP) as usize;
        let mut pop = Population {
            history: cfg.history()?,
            cfg,
            t_now: t_now(),
            log_t: (0..=n).map(|i| GRID_LO + i as f64 * GRID_STEP).collect(),
            formed: vec![0.0; n + 1],
            formed_total: 0.0,
            entries: Vec::new(),
            remnant_bins: Vec::new(),
            present_v: 0.0,
        };
        let mut prev_t = pow10(pop.log_t[0]);
        let mut prev_rate = pop.sfr(prev_t);
        for i in 1..=n {
            let t = pow10(pop.log_t[i]);
            let rate = pop.sfr(t);
            pop.formed[i] =
                pop.formed[i - 1] + 0.5 * (prev_rate * prev_t + rate * t) * math::ln(t / prev_t);
            prev_rate = rate;
            prev_t = t;
        }
        pop.formed_total = pop.formed[n];
        pop.entries = build_entries();
        pop.remnant_bins = build_remnants(pop.cfg.metallicity);
        pop.present_v = pop.v_light(pop.t_now);
        Ok(pop)
    }

    /// Star-formation rate at cosmic time t, Msun/yr (p1 3.4.2).
    pub fn sfr(&self, t: f64) -> f64 {
        let c = &self.cfg;
        if t <= self.t_now {
            return self.history.births_per_yr(t);
        }
        let x = t / c.star_formation_end_yr;
        if x > 30.0 {
            return 0.0;
        }
        self.history.births_per_yr(self.t_now)
            * math::powf(t / self.t_now, -c.sfr_decline_power)
            * math::exp(-x * x)
    }

    fn pos(t: f64) -> f64 {
        (math::log10(t) - GRID_LO) / GRID_STEP
    }

    /// Mass formed before cosmic time t, Msun (linear in the log grid).
    pub fn formed_before(&self, t: f64) -> f64 {
        if t <= pow10(GRID_LO) {
            return 0.0;
        }
        let lt = math::log10(t);
        if lt >= GRID_HI {
            return self.formed_total;
        }
        let pos = (lt - GRID_LO) / GRID_STEP;
        let i = (pos.floor() as usize).min(self.formed.len() - 2);
        self.formed[i] + (pos - i as f64) * (self.formed[i + 1] - self.formed[i])
    }

    fn slope(&self, i: usize) -> f64 {
        self.formed[i + 1] - self.formed[i]
    }

    /// Mass formed in [a, b), Msun. p1 B7 fixed: the piecewise-linear table is integrated exactly
    /// (no midpoint shortcut), so intervals add up; tiny intervals use log1p of the ratio.
    pub fn formed_between(&self, a: f64, b: f64) -> f64 {
        if !(b > a) {
            return 0.0;
        }
        let lo = pow10(GRID_LO);
        let top = pow10(GRID_HI);
        if b <= lo || a >= top {
            return 0.0;
        }
        let a2 = a.max(lo);
        let b2 = b.min(top);
        if !(b2 > a2) {
            return 0.0;
        }
        let last = self.formed.len() - 2;
        let pa = Population::pos(a2).max(0.0);
        let pb = Population::pos(b2).min((last + 1) as f64);
        let ia = (pa.floor() as usize).min(last);
        let ib = (pb.floor() as usize).min(last);
        let out = if ia == ib {
            let dpos = if a2 > lo && b2 < top {
                math::ln_1p((b2 - a2) / a2) / LN_10 / GRID_STEP
            } else {
                pb - pa
            };
            self.slope(ia) * dpos
        } else {
            self.slope(ia) * ((ia + 1) as f64 - pa)
                + (self.formed[ib] - self.formed[ia + 1])
                + self.slope(ib) * (pb - ib as f64)
        };
        out.max(0.0)
    }

    /// Birth time for a fraction u of all mass that will ever form.
    pub fn sample_birth(&self, u: f64) -> f64 {
        let target = u * self.formed_total;
        let i = bisect_right(&self.formed, target)
            .saturating_sub(1)
            .min(self.formed.len() - 2);
        let span = self.formed[i + 1] - self.formed[i];
        let f = if span > 0.0 {
            (target - self.formed[i]) / span
        } else {
            0.0
        };
        pow10(self.log_t[i] + f * GRID_STEP)
    }

    fn v_light(&self, t: f64) -> f64 {
        let mut total = 0.0;
        for e in &self.entries {
            if t > e.age_lo {
                total += e.per_msun
                    * self.formed_between(t - e.age_hi, t - e.age_lo)
                    * pow10(-0.4 * e.mv);
            }
        }
        total
    }

    /// Visibility radius of every entry for a magnitude limit (recomputed: no cache, p1 3.4.5).
    pub fn radii(&self, limit: f64) -> Vec<f64> {
        self.entries
            .iter()
            .map(|e| visibility_radius(e.mv, limit, 0.001))
            .collect()
    }

    /// Share of stars of this mass in the thin disk near the observer.
    pub fn local_factor(&self, m: f64) -> f64 {
        if m < FAINT_STAR_MASS {
            self.cfg.local_faint_star_fraction
        } else {
            1.0
        }
    }

    /// e^(-t / relaxation) (0 if the exponent exceeds 700).
    pub fn bound_fraction(&self, t: f64) -> f64 {
        let x = t / self.cfg.relaxation_yr;
        if x < 700.0 {
            math::exp(-x)
        } else {
            0.0
        }
    }

    /// e^(-t / tau_p); 1 with stable protons.
    pub fn baryon_fraction(&self, t: f64) -> f64 {
        match self.cfg.proton_lifetime_yr {
            None => 1.0,
            Some(tau) => {
                let x = t / tau;
                if x < 700.0 {
                    math::exp(-x)
                } else {
                    0.0
                }
            }
        }
    }

    /// Dim red stars lit by brown-dwarf collisions (Adams & Laughlin 1997 degenerate era).
    pub fn collision_lit_stars(&self, t: f64) -> f64 {
        if t < 1e9 {
            return 0.0;
        }
        BD_COLLISION_RATE
            * (t - 1e9).min(COLLISION_STAR_LIFE_YR)
            * self.bound_fraction(t)
            * self.baryon_fraction(t)
    }

    /// Fraction of a black-hole bin's holes that have not finished evaporating at t. Uses the
    /// same floored width as the final-flash rate, so census and events agree at all times (B6).
    pub fn bh_surviving(&self, bin: &RemnantBin, t: f64) -> f64 {
        match self.cfg.flash_model {
            FlashModel::Lognormal10 => match bin.end {
                Some(end) if t >= end => 0.0,
                _ => 1.0,
            },
            FlashModel::RemnantBins => {
                let z = (math::log10(t) - bin.log_end) / bin.log_sigma.max(BH_FLASH_MIN_SIGMA_DEX);
                1.0 - math::norm_cdf(z)
            }
        }
    }

    fn hole(&self, mass: f64, t: f64) -> HoleSummary {
        if t < self.cfg.first_stars_yr() {
            return HoleSummary {
                mass_msun: 0.0,
                status: BhStatus::NotFormed,
                evaporation_end_yr: None,
            };
        }
        match black_hole_state(mass, t, self.cfg.first_stars_yr()) {
            Ok(bh) => HoleSummary {
                mass_msun: bh.mass_msun,
                status: bh.status,
                evaporation_end_yr: Some(bh.evaporation_end_yr),
            },
            Err(_) => HoleSummary {
                mass_msun: 0.0,
                status: BhStatus::NotFormed,
                evaporation_end_yr: None,
            },
        }
    }

    /// The supermassive hole at the centre of this galaxy.
    pub fn central_black_hole(&self, t: f64) -> HoleSummary {
        self.hole(self.cfg.central_black_hole_msun, t)
    }

    /// The most massive hole of the wider universe (sets the end of the black-hole era).
    pub fn largest_black_hole(&self, t: f64) -> HoleSummary {
        self.hole(self.cfg.largest_black_hole_msun, t)
    }

    /// Counts and light of one galaxy at cosmic time t (expectation values, p1 3.4.7).
    pub fn census(&self, t_yr: f64) -> AstroResult<Census> {
        let t = positive("t_yr", t_yr)?;
        let mut by_stage: BTreeMap<Stage, f64> = BTreeMap::new();
        let mut by_class: BTreeMap<SpectralClass, f64> = BTreeMap::new();
        let (mut n_stars, mut mass_stars, mut lum_total, mut lum_t) = (0.0, 0.0, 0.0, 0.0);
        for e in &self.entries {
            if t <= e.age_lo {
                continue;
            }
            let n = e.per_msun * self.formed_between(t - e.age_hi, t - e.age_lo);
            if n <= 0.0 {
                continue;
            }
            *by_stage.entry(e.stage).or_insert(0.0) += n;
            *by_class.entry(e.class).or_insert(0.0) += n;
            n_stars += n;
            mass_stars += n * e.m;
            lum_total += n * e.lum;
            lum_t += n * e.lum * e.teff;
        }
        let keep = self.baryon_fraction(t);
        let mut rem = RemnantCounts::default();
        let mut rem_mass = RemnantCounts::default();
        for b in &self.remnant_bins {
            if b.kind == RemnantKind::None || t <= b.death_age {
                continue;
            }
            let mut n = b.per_msun * self.formed_before(t - b.death_age);
            match b.kind {
                RemnantKind::BlackHole => {
                    n *= self.bh_surviving(b, t);
                    rem.black_hole += n;
                    rem_mass.black_hole += n * b.mass;
                }
                RemnantKind::WhiteDwarf => {
                    n *= keep;
                    rem.white_dwarf += n;
                    rem_mass.white_dwarf += n * b.mass;
                }
                RemnantKind::NeutronStar => {
                    n *= keep;
                    rem.neutron_star += n;
                    rem_mass.neutron_star += n * b.mass;
                }
                _ => {}
            }
        }
        let central = self.central_black_hole(t);
        if central.mass_msun > 0.0 {
            rem.black_hole += 1.0;
            rem_mass.black_hole += central.mass_msun;
        }
        let formed = self.formed_before(t);
        Ok(Census {
            t_yr: t,
            sfr_msun_yr: self.sfr(t),
            formed_msun: formed,
            stars: n_stars,
            stellar_mass_msun: mass_stars,
            by_stage,
            by_spectral_class: by_class,
            white_dwarfs: rem.white_dwarf,
            neutron_stars: rem.neutron_star,
            black_holes: rem.black_hole,
            remnant_mass_msun: rem_mass,
            brown_dwarfs: Imf::number(M_BD, H_BURNING_LIMIT) * formed * keep,
            brown_dwarf_mass_msun: Imf::mass(M_BD, H_BURNING_LIMIT) * formed * keep,
            collision_lit_stars: self.collision_lit_stars(t),
            luminosity_lsun: lum_total,
            mean_teff_k: if lum_total > 0.0 {
                Some(lum_t / lum_total)
            } else {
                None
            },
            central_black_hole: central,
            largest_black_hole: self.largest_black_hole(t),
            fraction_still_bound: self.bound_fraction(t),
            baryon_fraction_left: keep,
        })
    }
}

fn bin_edges(b: usize) -> (f64, f64, f64) {
    let lo = math::ln(H_BURNING_LIMIT);
    let hi = math::ln(M_MAX);
    let m1 = math::exp(lo + (hi - lo) * b as f64 / BINS as f64);
    let m2 = math::exp(lo + (hi - lo) * (b + 1) as f64 / BINS as f64);
    (m1, m2, math::sqrt(m1 * m2))
}

fn build_entries() -> Vec<Entry> {
    let mut out = Vec::new();
    for b in 0..BINS {
        let (m1, m2, m) = bin_edges(b);
        let per = Imf::number(m1, m2);
        let h = scale_height(m);
        for span in schedule(m) {
            let edges: &[f64] = if matches!(span.stage, Stage::RedGiant | Stage::AsymptoticGiant) {
                &GIANT_EDGES
            } else {
                &EVEN_EDGES
            };
            for w in edges.windows(2) {
                let (lum, teff) = stage_light(m, span.stage, 0.5 * (w[0] + w[1]));
                let d = span.age_end - span.age_start;
                out.push(Entry {
                    age_lo: span.age_start + d * w[0],
                    age_hi: span.age_start + d * w[1],
                    per_msun: per,
                    m,
                    stage: span.stage,
                    lum,
                    teff,
                    mv: absolute_v(lum, teff),
                    h,
                    class: spectral_class(teff),
                });
            }
        }
    }
    out
}

fn bh_end(mass: f64) -> f64 {
    evaporation_start_raw(mass) + hawking_lifetime_raw(mass)
}

fn build_remnants(z: f64) -> Vec<RemnantBin> {
    let mut out = Vec::new();
    for b in 0..BINS {
        let (m1, m2, m) = bin_edges(b);
        let rem = remnant_raw(m, z);
        let (end, log_end, log_sigma) = if rem.kind == RemnantKind::BlackHole {
            let e = bh_end(rem.mass_msun);
            // Spread of the end time over the bin: remnant masses at the bin edges.
            let lo_mass = remnant_raw(m1, z);
            let hi_mass = remnant_raw(m2, z);
            let l1 = if lo_mass.kind == RemnantKind::BlackHole {
                math::log10(bh_end(lo_mass.mass_msun))
            } else {
                math::log10(e)
            };
            let l2 = if hi_mass.kind == RemnantKind::BlackHole {
                math::log10(bh_end(hi_mass.mass_msun))
            } else {
                math::log10(e)
            };
            (
                Some(e),
                math::log10(e),
                ((l2 - l1).abs() / math::sqrt(12.0)).max(0.05),
            )
        } else {
            (None, 0.0, 1.0)
        };
        out.push(RemnantBin {
            death_age: super::stellar::death_age(m),
            per_msun: Imf::number(m1, m2),
            kind: rem.kind,
            mass: rem.mass_msun,
            end,
            log_end,
            log_sigma,
        });
    }
    out
}

/// Remnant counts or masses by kind.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemnantCounts {
    pub white_dwarf: f64,
    pub neutron_star: f64,
    pub black_hole: f64,
}

/// A summary of one big black hole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoleSummary {
    pub mass_msun: f64,
    pub status: BhStatus,
    pub evaporation_end_yr: Option<f64>,
}

/// Census of one galaxy (expectation values).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Census {
    pub t_yr: f64,
    pub sfr_msun_yr: f64,
    pub formed_msun: f64,
    pub stars: f64,
    pub stellar_mass_msun: f64,
    pub by_stage: BTreeMap<Stage, f64>,
    pub by_spectral_class: BTreeMap<SpectralClass, f64>,
    pub white_dwarfs: f64,
    pub neutron_stars: f64,
    pub black_holes: f64,
    pub remnant_mass_msun: RemnantCounts,
    pub brown_dwarfs: f64,
    pub brown_dwarf_mass_msun: f64,
    pub collision_lit_stars: f64,
    pub luminosity_lsun: f64,
    pub mean_teff_k: Option<f64>,
    pub central_black_hole: HoleSummary,
    pub largest_black_hole: HoleSummary,
    pub fraction_still_bound: f64,
    pub baryon_fraction_left: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pop() -> Population {
        Population::new(StarsConfig::default()).unwrap()
    }

    #[test]
    fn imf_integrals() {
        assert!((Imf::mass_norm() - 2.414248).abs() < 1e-5);
        assert!((Imf::objects_per_msun() - 2.605701).abs() < 1e-5);
        assert!((Imf::number(0.08, 150.0) - 1.637775).abs() < 1e-5);
        assert!((Imf::number(8.0, 150.0) - 0.0104353).abs() < 1e-6);
        let n = Imf::number(8.0, 150.0);
        assert!(n > 0.008 && n < 0.014);
        let mut big = 0usize;
        for i in 0..20000 {
            let u = (i as f64 + 0.5) / 20000.0;
            let m = Imf::sample(u, 0.08);
            assert!((0.08..=150.0).contains(&m));
            if m >= 8.0 {
                big += 1;
            }
        }
        let want = Imf::number(8.0, 150.0) / Imf::number(0.08, 150.0) * 20000.0;
        assert!((big as f64 - want).abs() < 0.45 * want, "{big} vs {want}");
    }

    #[test]
    fn sfr_history() {
        let p = pop();
        let tn = t_now();
        assert!((1.0..3.0).contains(&p.sfr(tn)));
        let mut best = (0.0, 0.0);
        let mut t = 1e9;
        while t < 1.3e10 {
            let s = p.sfr(t);
            if s > best.1 {
                best = (t, s);
            }
            t += 1e7;
        }
        assert!(best.0 > 2.5e9 && best.0 < 4.5e9, "{best:?}");
        let mut prev = f64::INFINITY;
        for &t in &[1e13, 2e13, 5e13, 1e14] {
            let s = p.sfr(t);
            assert!(s > 0.0 && s < prev);
            prev = s;
        }
        assert!(p.sfr(4e15) < 1e-300);
    }

    #[test]
    fn formed_between_is_additive() {
        let p = pop();
        let (a, m, b) = (5e9, 5e9 + 1.0, 9e9);
        let whole = p.formed_between(a, b);
        let parts = p.formed_between(a, m) + p.formed_between(m, b);
        assert!((whole - parts).abs() <= 1e-9 * whole);
        let tiny = p.formed_between(1e10, 1e10 + 1.0);
        assert!((tiny / p.sfr(1e10) - 1.0).abs() < 1e-2, "{tiny}");
        assert_eq!(p.formed_between(3.0, 2.0), 0.0);
    }

    #[test]
    fn milky_way_today() {
        let p = pop();
        let c = p.census(t_now()).unwrap();
        assert!(
            c.stellar_mass_msun > 3e10 && c.stellar_mass_msun < 8e10,
            "{}",
            c.stellar_mass_msun
        );
        assert!(c.stars > 5e10 && c.stars < 4e11, "{}", c.stars);
        assert!(c.luminosity_lsun > 2e10 && c.luminosity_lsun < 8e10);
        assert!(c.white_dwarfs > 5e9 && c.white_dwarfs < 2e10);
        assert!(c.neutron_stars > 3e8 && c.neutron_stars < 2e9);
        assert!(c.black_holes > 5e7 && c.black_holes < 5e8);
        assert!(
            (c.formed_msun / 8.897e10 - 1.0).abs() < 0.02,
            "{}",
            c.formed_msun
        );
        assert!((c.stars / 1.335e11 - 1.0).abs() < 0.03, "{}", c.stars);
        assert!(
            (c.brown_dwarfs / 8.61e10 - 1.0).abs() < 0.03,
            "{}",
            c.brown_dwarfs
        );
        assert!((c.sfr_msun_yr - 1.65).abs() < 1e-9);
        // p1 3.4.7 reference values (defaults, T_NOW), held to 1%.
        let near = |name: &str, v: f64, want: f64| {
            assert!((v / want - 1.0).abs() < 0.01, "{name} {v} vs {want}");
        };
        near("stellar_mass", c.stellar_mass_msun, 3.995e10);
        near("luminosity", c.luminosity_lsun, 5.947e10);
        near("white_dwarfs", c.white_dwarfs, 1.126e10);
        near("neutron_stars", c.neutron_stars, 8.17e8);
        near("black_holes", c.black_holes, 1.774e8);
    }

    #[test]
    fn future_census() {
        let p = pop();
        let c13 = p.census(1e13).unwrap();
        let c15 = p.census(1e15).unwrap();
        assert!(c13.stars > c15.stars);
        assert!(c15.white_dwarfs > 0.5 * c13.white_dwarfs);
        assert!(p.census(5e13).unwrap().stars > 1.0);
        let lit16 = p.collision_lit_stars(1e16);
        assert!(lit16 > 10.0 && lit16 < 200.0, "{lit16}");
        assert!(p.collision_lit_stars(1e22) < 1e-100);
        for &t in &[t_now(), 1e15, 1e60, 1e150] {
            let c = p.census(t).unwrap();
            assert!(serde_json::to_string(&c).is_ok());
            assert!(c.stars.is_finite() && c.black_holes.is_finite());
        }
    }

    #[test]
    fn photometry() {
        let r = visibility_radius(4.83, 6.0, 0.001);
        assert!((r - 17.006).abs() < 0.01, "{r}");
        assert_eq!(visibility_radius(99.0, 6.0, 0.001), 0.0);
        assert!((slab_volume(10.0, 300.0) - 4.0 / 3.0 * math::PI * 1000.0).abs() < 1e-9);
        let v_small = exponential_disk_volume(1.0, 300.0);
        assert!((v_small / (4.0 / 3.0 * math::PI / 600.0) - 1.0).abs() < 2e-3);
        assert_eq!(absolute_v(0.0, 5000.0), 99.0);
    }
}
