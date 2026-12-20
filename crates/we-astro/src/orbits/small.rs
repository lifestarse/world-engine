//! Asteroids and comets (p2 3.12): every body depends only on (system stream, family, index).

use super::consts::{C_AU_YR, DEG, MU_SUN, TWO_PI};
use super::kepler::{position_raw, Elements};
use crate::util::{wrap_2pi, Complex};
use super::secular::SecularModel;
use super::system::StarSystem;
use crate::domains;
use crate::error::{AstroError, AstroResult};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use we_core::math;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmallKind {
    Asteroid,
    Nea,
    Jfc,
    Oort,
}

impl SmallKind {
    pub const ALL: [SmallKind; 4] = [SmallKind::Asteroid, SmallKind::Nea, SmallKind::Jfc, SmallKind::Oort];
    pub fn name(self) -> &'static str {
        match self {
            SmallKind::Asteroid => "asteroid",
            SmallKind::Nea => "nea",
            SmallKind::Jfc => "jfc",
            SmallKind::Oort => "oort",
        }
    }
    pub fn is_comet(self) -> bool {
        matches!(self, SmallKind::Jfc | SmallKind::Oort)
    }
    /// Cumulative N(>D) anchors (D km, N); power law between anchors. Orders of magnitude from
    /// observational estimates; the last anchor is the catalogue's upper edge. \[unverified\]
    pub fn sfd(self) -> &'static [(f64, f64)] {
        match self {
            SmallKind::Asteroid => &[(1.0, 1.1e6), (10.0, 8.0e3), (100.0, 200.0), (900.0, 1.0)],
            SmallKind::Nea => &[(0.14, 2.5e4), (1.0, 950.0), (10.0, 4.0), (35.0, 0.5)],
            SmallKind::Jfc => &[(1.0, 1.0e3), (60.0, 0.42)],
            SmallKind::Oort => &[(1.0, 1.0e11), (100.0, 1.0e7)],
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SmallType {
    C,
    S,
    M,
    Comet,
}

/// Taxonomy: (type, probability, density kg/m^3, albedo).
pub const TAXONOMY: [(SmallType, f64, f64, f64); 3] = [(SmallType::C, 0.60, 1400.0, 0.05), (SmallType::S, 0.30, 2700.0, 0.20), (SmallType::M, 0.10, 5300.0, 0.15)];
/// Kirkwood gaps: period ratios to the giant 3:1, 5:2, 7:3, 2:1.
pub const KIRKWOOD: [f64; 4] = [3.0, 2.5, 7.0 / 3.0, 2.0];
pub const KIRKWOOD_WIDTH: f64 = 0.012;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmallBody {
    /// "asteroid-17", "nea-0", ...
    pub id: String,
    pub kind: SmallKind,
    pub index: u64,
    pub a_au: f64,
    pub e: f64,
    pub i_deg: f64,
    pub node_deg: f64,
    pub argp_deg: f64,
    pub m0_deg: f64,
    pub epoch_yr: f64,
    pub diameter_km: f64,
    pub density_kg_m3: f64,
    pub albedo: f64,
    pub mass_kg: f64,
    #[serde(rename = "type")]
    pub type_: SmallType,
    /// \[NEW\] (p2 7.12) secular perturbation by the planets; None = unperturbed Kepler orbit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secular: Option<SmallSecular>,
}

/// \[NEW\] Above this ratio of semi-major axes the low-order secular expansion is meaningless
/// (orbit-crossing bodies); coefficients are evaluated at the cap instead. [unverified]
pub const SMALL_ALPHA_CAP: f64 = 0.8;
/// \[NEW\] Cap on one forced e (or sin I/2) term: near a secular resonance (nu6 at ~2.1 AU) the
/// linear forced amplitude diverges. [unverified]
pub const SMALL_FORCED_CAP: f64 = 0.1;
/// \[NEW\] Bodies with I above this (deg) or e above `SMALL_E_LIMIT` are left unperturbed.
pub const SMALL_I_LIMIT_DEG: f64 = 60.0;
pub const SMALL_E_LIMIT: f64 = 0.95;
/// Upper bound on the eccentricity of a perturbed body.
pub const SMALL_E_MAX: f64 = 0.99;

/// \[NEW\] (p2 7.12) Test-particle Laplace-Lagrange theory of a small body (Murray & Dermott 1999
/// 7.5-7.6, eqs. 7.55-7.58, 7.66-7.76).
///
/// With alpha_j, alpha_bar_j as for the planets:
/// * A = n/4 sum_j (m_j/M) alpha_j alpha_bar_j b_{3/2}^(1)(alpha_j) (+ GR), free perihelion rate;
/// * A_j = -n/4 (m_j/M) alpha_j alpha_bar_j b_{3/2}^(2)(alpha_j);
/// * B = -A (free node rate), B_j = n/4 (m_j/M) alpha_j alpha_bar_j b_{3/2}^(1)(alpha_j);
/// * forced z(t) = -sum_i nu_i / (A - g_i) exp(i g_i t), nu_i = sum_j A_j e_ji (complex mode
///   amplitudes of the planets' secular model), and likewise zeta with B, s_i and mu_i.
///
/// The free terms are fixed so the elements equal the catalogue ones at the body's epoch; the
/// mean longitude keeps its Kepler rate (M = lambda - varpi).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmallSecular {
    /// Free precession of the perihelion, rad/yr.
    pub a_rad_yr: f64,
    /// Free regression of the node, rad/yr.
    pub b_rad_yr: f64,
    /// Forced e-vector terms (g_i rad/yr, coefficient at the model epoch).
    pub forced_e: Vec<(f64, Complex)>,
    /// Forced zeta terms (s_i rad/yr, coefficient at the model epoch).
    pub forced_i: Vec<(f64, Complex)>,
    /// Free z and zeta at the body's epoch.
    pub free_z: Complex,
    pub free_zeta: Complex,
    pub model_epoch_yr: f64,
    /// \[NEW\] (p2 8, secular segments) the theory re-derived for every other secular segment of
    /// the system, sorted by start. Each piece is matched to its neighbour at the shared boundary,
    /// so (z, zeta) are continuous across planet-changing collisions. Empty for a system without
    /// segments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<SmallSecularPiece>,
}

/// \[NEW\] The small-body theory of one secular segment other than the one at the body's epoch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmallSecularPiece {
    /// Interval [start, end) of the segment, yr; None = unbounded (before the first or after the
    /// last planet-changing event).
    pub start_yr: Option<f64>,
    pub end_yr: Option<f64>,
    /// Time at which `free_z`/`free_zeta` are given (the boundary shared with the anchor side).
    pub ref_yr: f64,
    pub a_rad_yr: f64,
    pub b_rad_yr: f64,
    pub forced_e: Vec<(f64, Complex)>,
    pub forced_i: Vec<(f64, Complex)>,
    pub free_z: Complex,
    pub free_zeta: Complex,
    pub model_epoch_yr: f64,
}

impl SmallSecularPiece {
    fn state(&self, t_yr: f64) -> (Complex, Complex) {
        let dm = t_yr - self.model_epoch_yr;
        let db = t_yr - self.ref_yr;
        (
            self.free_z * Complex::cis(self.a_rad_yr * db) + SmallSecular::forced(&self.forced_e, dm),
            self.free_zeta * Complex::cis(self.b_rad_yr * db) + SmallSecular::forced(&self.forced_i, dm),
        )
    }
}

/// Free rates and forced terms of one segment (internal).
struct PieceTheory {
    a: f64,
    b: f64,
    forced_e: Vec<(f64, Complex)>,
    forced_i: Vec<(f64, Complex)>,
    model_epoch_yr: f64,
}

impl SmallSecular {
    fn forced(terms: &[(f64, Complex)], dt: f64) -> Complex {
        let mut z = Complex::ZERO;
        for (f, c) in terms {
            z += *c * Complex::cis(f * dt);
        }
        z
    }

    /// (z, zeta) at t for a body of epoch `epoch_yr`.
    pub fn state(&self, epoch_yr: f64, t_yr: f64) -> (Complex, Complex) {
        if let Some(p) = self.pieces.iter().find(|p| p.start_yr.is_none_or(|s| t_yr >= s) && p.end_yr.is_none_or(|e| t_yr < e)) {
            return p.state(t_yr);
        }
        let dm = t_yr - self.model_epoch_yr;
        let db = t_yr - epoch_yr;
        let z = self.free_z * Complex::cis(self.a_rad_yr * db) + SmallSecular::forced(&self.forced_e, dm);
        let zeta = self.free_zeta * Complex::cis(self.b_rad_yr * db) + SmallSecular::forced(&self.forced_i, dm);
        (z, zeta)
    }

    /// Largest e the body can reach (free + all forced amplitudes).
    pub fn e_max(&self) -> f64 {
        let bound = |free: Complex, forced: &[(f64, Complex)]| free.abs() + forced.iter().map(|(_, c)| c.abs()).sum::<f64>();
        self.pieces.iter().map(|p| bound(p.free_z, &p.forced_e)).fold(bound(self.free_z, &self.forced_e), f64::max).min(SMALL_E_MAX)
    }

    /// Bounds on |dz/dt| and |dzeta/dt|, 1/yr (for drift margins of the encounter search).
    pub fn rate_bounds(&self) -> (f64, f64) {
        let rate = |k: f64, free: Complex, forced: &[(f64, Complex)]| k.abs() * free.abs() + forced.iter().map(|(f, c)| f.abs() * c.abs()).sum::<f64>();
        let mut dz = rate(self.a_rad_yr, self.free_z, &self.forced_e);
        let mut dzeta = rate(self.b_rad_yr, self.free_zeta, &self.forced_i);
        for p in &self.pieces {
            dz = dz.max(rate(p.a_rad_yr, p.free_z, &p.forced_e));
            dzeta = dzeta.max(rate(p.b_rad_yr, p.free_zeta, &p.forced_i));
        }
        (dz, dzeta)
    }
}

/// b_{3/2}^(1) and b_{3/2}^(2) in one periodic-trapezoid pass (x^-3/2 via sqrt, no powf).
fn laplace_32_pair(alpha: f64) -> (f64, f64) {
    let n = (128usize).max((32.0 / (1.0 - alpha).max(1e-3)) as usize);
    let step = TWO_PI / n as f64;
    let (mut b1, mut b2) = (0.0, 0.0);
    for m in 0..n {
        let psi = m as f64 * step;
        let c = math::cos(psi);
        let d = 1.0 - 2.0 * alpha * c + alpha * alpha;
        let w = 1.0 / (d * math::sqrt(d));
        b1 += c * w;
        b2 += (2.0 * c * c - 1.0) * w;
    }
    (b1 * step / math::PI, b2 * step / math::PI)
}

/// The secular segments of a system as (start, end, model), in time order: the epoch model
/// governs (-inf, first segment), each segment [its epoch, next epoch).
fn segment_spans(sys: &StarSystem) -> Vec<(f64, f64, &SecularModel)> {
    let mut out = Vec::with_capacity(sys.segments.len() + 1);
    let mut start = f64::NEG_INFINITY;
    let mut model = &sys.secular;
    for seg in &sys.segments {
        out.push((start, seg.epoch_yr, model));
        start = seg.epoch_yr;
        model = seg;
    }
    out.push((start, f64::INFINITY, model));
    out
}

/// Free rates and forced terms of a body under one secular model; planet masses are taken at
/// `t_mass` (the start of the segment, or the body's epoch for the anchor piece).
fn piece_theory(sys: &StarSystem, b: &SmallBody, model: &SecularModel, t_mass: f64) -> PieceTheory {
    let star = sys.star.mass_msun;
    let n = small_mean_motion(sys, b);
    let a = b.a_au;
    let mut big_a = 3.0 * n * MU_SUN * star / (C_AU_YR * C_AU_YR * a * (1.0 - b.e * b.e));
    let mut a_j = Vec::with_capacity(model.names.len());
    let mut b_j = Vec::with_capacity(model.names.len());
    for name in &model.names {
        let (aj, mj) = match sys.planet(name) {
            Ok(p) => {
                let m = sys.mass_at(name, t_mass).unwrap_or(p.mass_kg);
                (p.a_au, p.mass_msun * m / p.mass_kg)
            }
            Err(_) => (1.0, 0.0),
        };
        let (alpha, alpha_bar) = if aj > a {
            let x = (a / aj).min(SMALL_ALPHA_CAP);
            (x, x)
        } else {
            ((aj / a).min(SMALL_ALPHA_CAP), 1.0)
        };
        let (b1, b2) = laplace_32_pair(alpha);
        let pref = 0.25 * n * mj / star * alpha * alpha_bar;
        big_a += pref * b1;
        a_j.push(-pref * b2);
        b_j.push(pref * b1);
    }
    let big_b = -big_a;
    let cap = |c: Complex| -> Complex {
        let r = c.abs();
        if r > SMALL_FORCED_CAP {
            c.scale(SMALL_FORCED_CAP / r)
        } else {
            c
        }
    };
    let mut forced_e = Vec::with_capacity(model.g.len());
    for i in 0..model.g.len() {
        let mut nu = Complex::ZERO;
        for (j, aj) in a_j.iter().enumerate() {
            nu += model.e_amp[j][i].scale(*aj);
        }
        let den = big_a - model.g[i];
        let c = if den.abs() > 1e-15 { nu.scale(-1.0 / den) } else { Complex::ZERO };
        forced_e.push((model.g[i], cap(c)));
    }
    let mut forced_i = Vec::with_capacity(model.s.len());
    for i in 0..model.s.len() {
        let mut mu = Complex::ZERO;
        for (j, bj) in b_j.iter().enumerate() {
            mu += model.i_amp[j][i].scale(*bj);
        }
        let den = big_b - model.s[i];
        let c = if den.abs() > 1e-15 { mu.scale(-1.0 / den) } else { Complex::ZERO };
        forced_i.push((model.s[i], cap(c)));
    }
    PieceTheory { a: big_a, b: big_b, forced_e, forced_i, model_epoch_yr: model.epoch_yr }
}

/// A piece matched to the state (z, zeta) at its boundary `ref_yr`.
fn matched_piece(th: PieceTheory, start: f64, end: f64, ref_yr: f64, z: Complex, zeta: Complex) -> SmallSecularPiece {
    let dm = ref_yr - th.model_epoch_yr;
    SmallSecularPiece {
        start_yr: start.is_finite().then_some(start),
        end_yr: end.is_finite().then_some(end),
        ref_yr,
        a_rad_yr: th.a,
        b_rad_yr: th.b,
        free_z: z - SmallSecular::forced(&th.forced_e, dm),
        free_zeta: zeta - SmallSecular::forced(&th.forced_i, dm),
        forced_e: th.forced_e,
        forced_i: th.forced_i,
        model_epoch_yr: th.model_epoch_yr,
    }
}

/// \[NEW\] (p2 7.12) The secular theory of a body in a system (None when the body is outside the
/// theory's range: Oort comets, I > 60 deg, e > 0.95, or a system without planets).
///
/// The anchor theory comes from the secular segment in force at the body's epoch; every other
/// segment (after or before planet-changing collisions) gets its own free rates and forced terms,
/// re-derived from that segment's planets and masses and matched at the segment boundary
/// (\[NEW\], p2 8 "secular segments"): a collision that removes or shrinks a planet changes the
/// precession of every small body from that instant on, without a jump in its elements.
pub fn small_secular(sys: &StarSystem, b: &SmallBody) -> Option<SmallSecular> {
    if b.kind == SmallKind::Oort || b.i_deg.abs() > SMALL_I_LIMIT_DEG || b.e > SMALL_E_LIMIT || !(b.a_au > 0.0) {
        return None;
    }
    let spans = segment_spans(sys);
    let k = spans.iter().position(|(s, e, _)| b.epoch_yr >= *s && b.epoch_yr < *e).unwrap_or(spans.len() - 1);
    let model = spans[k].2;
    if model.names.is_empty() {
        return None;
    }
    let th = piece_theory(sys, b, model, b.epoch_yr);
    let dm = b.epoch_yr - model.epoch_yr;
    let z0 = Complex::from_polar(b.e, (b.node_deg + b.argp_deg) * DEG);
    let zeta0 = Complex::from_polar(math::sin(b.i_deg * DEG / 2.0), b.node_deg * DEG);
    let mut out = SmallSecular {
        a_rad_yr: th.a,
        b_rad_yr: th.b,
        free_z: z0 - SmallSecular::forced(&th.forced_e, dm),
        free_zeta: zeta0 - SmallSecular::forced(&th.forced_i, dm),
        forced_e: th.forced_e,
        forced_i: th.forced_i,
        model_epoch_yr: model.epoch_yr,
        pieces: Vec::new(),
    };
    // Forward: each later segment starts where the previous one ends.
    let mut later = Vec::new();
    for (start, end, m) in spans.iter().skip(k + 1) {
        let (z, zeta) = match later.last() {
            Some(p) => SmallSecularPiece::state(p, *start),
            None => out.state(b.epoch_yr, *start),
        };
        later.push(matched_piece(piece_theory(sys, b, m, *start), *start, *end, *start, z, zeta));
    }
    // Backward: each earlier segment ends where the next one starts.
    let mut earlier: Vec<SmallSecularPiece> = Vec::new();
    for j in (0..k).rev() {
        let (start, end, m) = spans[j];
        let (z, zeta) = match earlier.last() {
            Some(p) => p.state(end),
            None => out.state(b.epoch_yr, end),
        };
        let t_mass = if start.is_finite() { start } else { end - 1.0 };
        earlier.push(matched_piece(piece_theory(sys, b, m, t_mass), start, end, end, z, zeta));
    }
    earlier.reverse();
    out.pieces = earlier.into_iter().chain(later).collect();
    Some(out)
}

/// \[NEW\] Osculating-like mean elements of a small body at t, with its secular perturbation.
pub fn small_body_elements(sys: &StarSystem, b: &SmallBody, t_yr: f64) -> Elements {
    let n = small_mean_motion(sys, b);
    let varpi0 = (b.node_deg + b.argp_deg) * DEG;
    let lambda = b.m0_deg * DEG + varpi0 + n * (t_yr - b.epoch_yr);
    let (e, inc, node, varpi) = match &b.secular {
        None => (b.e, b.i_deg * DEG, b.node_deg * DEG, varpi0),
        Some(s) => {
            let (z, zeta) = s.state(b.epoch_yr, t_yr);
            let e = z.abs().min(SMALL_E_MAX);
            let varpi = if z.abs() > 1e-12 { math::atan2(z.im, z.re) } else { varpi0 };
            let node = if zeta.abs() > 1e-12 { math::atan2(zeta.im, zeta.re) } else { b.node_deg * DEG };
            (e, 2.0 * math::asin(zeta.abs().min(1.0)), node, varpi)
        }
    };
    Elements { a: b.a_au, e, inc, node, argp: varpi - node, mean_anomaly: wrap_2pi(lambda - varpi), varpi }
}

impl SmallBody {
    /// Absolute magnitude H = 5 log10(1329 / (D sqrt(p))).
    pub fn absolute_magnitude(&self) -> f64 {
        5.0 * math::log10(1329.0 / (self.diameter_km * math::sqrt(self.albedo)))
    }
    pub fn perihelion_au(&self) -> f64 {
        self.a_au * (1.0 - self.e)
    }
    pub fn aphelion_au(&self) -> f64 {
        self.a_au * (1.0 + self.e)
    }
    /// \[NEW\] Largest e over all time under the secular perturbation.
    pub fn e_max(&self) -> f64 {
        self.secular.as_ref().map(|s| s.e_max().max(self.e)).unwrap_or(self.e)
    }
    /// \[NEW\] Smallest perihelion distance over all time, AU.
    pub fn perihelion_min_au(&self) -> f64 {
        self.a_au * (1.0 - self.e_max())
    }
    /// \[NEW\] Largest aphelion distance over all time, AU.
    pub fn aphelion_max_au(&self) -> f64 {
        self.a_au * (1.0 + self.e_max())
    }
    /// \[NEW\] Upper bound on how far the orbit (at fixed mean longitude) moves per year, AU/yr.
    pub fn drift_au_per_yr(&self) -> f64 {
        match &self.secular {
            None => 0.0,
            Some(s) => {
                let (dz, dzeta) = s.rate_bounds();
                self.a_au * (2.0 * dz + 4.0 * dzeta)
            }
        }
    }
}

/// Diameter whose cumulative count is n (inverse of [`count_larger`] on the anchor range).
pub fn diameter_at_count(kind: SmallKind, n: f64) -> f64 {
    let t = kind.sfd();
    for w in t.windows(2) {
        let ((d1, n1), (d2, n2)) = (w[0], w[1]);
        if n >= n2 {
            let slope = math::ln(d2 / d1) / math::ln(n2 / n1);
            return d1 * math::powf(n / n1, slope);
        }
    }
    t[t.len() - 1].0
}

/// Expected number of family members larger than D (p2 7.7 fixed): the first segment is
/// extrapolated below the first anchor; the count falls to 0 at the top anchor.
pub fn count_larger(kind: SmallKind, diameter_km: f64) -> f64 {
    let t = kind.sfd();
    let (d_last, _) = t[t.len() - 1];
    if !(diameter_km > 0.0) {
        return f64::INFINITY;
    }
    if diameter_km >= d_last {
        return 0.0;
    }
    let seg = t.windows(2).position(|w| diameter_km <= w[1].0).unwrap_or(t.len() - 2);
    let ((d1, n1), (d2, n2)) = (t[seg], t[seg + 1]);
    let n = n1 * math::powf(diameter_km / d1, math::ln(n2 / n1) / math::ln(d2 / d1));
    if seg == t.len() - 2 {
        // Taper the last segment to 0 at the top anchor so N(>D) is continuous there.
        let s = (math::ln(diameter_km / d1) / math::ln(d_last / d1)).clamp(0.0, 1.0);
        return (n - n2 * s).max(0.0);
    }
    n
}

/// Rate of impacts on Earth by bodies larger than D, /yr: about one per 0.7 Myr for 1 km
/// (Earth calibration; see [`super::impacts`] for the system-derived rate).
pub fn impact_rate_per_year(diameter_km: f64) -> AstroResult<f64> {
    if !diameter_km.is_finite() || diameter_km <= 0.0 {
        return Err(AstroError::BadParam("diameter must be positive"));
    }
    Ok(1.5e-6 * math::powf(diameter_km, -2.2))
}

fn in_gap(a: f64, giant_a: f64) -> bool {
    KIRKWOOD.iter().any(|&ratio| {
        let res = giant_a * math::powf(ratio, -2.0 / 3.0);
        (a - res).abs() < KIRKWOOD_WIDTH * res
    })
}

/// One small body; repeated calls give the same body in any order.
pub fn small_body(sys: &StarSystem, kind: SmallKind, index: u64) -> SmallBody {
    let mut r = sys.stream().domain(domains::ORBITS_SMALL).sub((kind.name(), index)).seq();
    let belt = &sys.belts.asteroid;
    let (giant, home) = (belt.giant_a, sys.belts.home_a);
    let (a, e, inc) = match kind {
        SmallKind::Asteroid => {
            let mut a = r.range_f64(belt.a_min, belt.a_max);
            for _ in 1..64 {
                if !in_gap(a, giant) {
                    break;
                }
                a = r.range_f64(belt.a_min, belt.a_max);
            }
            (a, (0.14 * r.normal()).abs().min(0.4), (9.0 * r.normal()).abs().min(35.0))
        }
        SmallKind::Nea => {
            let (mut a, mut e) = (0.0, 0.0);
            for _ in 0..64 {
                a = home * math::exp(r.range_f64(math::ln(0.7), math::ln(3.2)));
                e = r.range_f64(0.05, 0.8);
                if a * (1.0 - e) < 1.3 * home {
                    break;
                }
            }
            (a, e, (20.0 * r.normal()).abs().min(60.0))
        }
        SmallKind::Jfc => {
            let q = r.range_f64(0.9, 5.5) * home;
            let a = (q * 1.15).max(giant * r.range_f64(0.55, 2.0));
            (a, 1.0 - q / a, (11.0 * r.normal()).abs().min(40.0))
        }
        SmallKind::Oort => {
            let a = math::exp(r.range_f64(math::ln(2000.0), math::ln(40000.0)));
            let q = r.range_f64(0.3, 8.0) * home;
            (a, 1.0 - q / a, math::acos(r.range_f64(-1.0, 1.0)) / DEG)
        }
    };
    let node = r.range_f64(0.0, 360.0);
    let argp = r.range_f64(0.0, 360.0);
    let mean = r.range_f64(0.0, 360.0);
    let t = kind.sfd();
    let (n_hi, n_lo) = (t[0].1, t[t.len() - 1].1);
    let diameter = diameter_at_count(kind, n_hi - r.unit() * (n_hi - n_lo));
    let u = r.unit();
    let mut tax = TAXONOMY[0];
    let mut acc = 0.0;
    for row in TAXONOMY {
        acc += row.1;
        if u <= acc {
            tax = row;
            break;
        }
    }
    let (density, albedo, type_) = if kind.is_comet() { (600.0, 0.04, SmallType::Comet) } else { (tax.2, tax.3, tax.0) };
    let mut body = SmallBody {
        id: format!("{}-{index}", kind.name()),
        kind,
        index,
        a_au: a,
        e,
        i_deg: inc,
        node_deg: node,
        argp_deg: argp,
        m0_deg: mean,
        epoch_yr: 0.0,
        diameter_km: diameter,
        density_kg_m3: density,
        albedo,
        mass_kg: math::PI / 6.0 * density * math::powi(diameter * 1000.0, 3),
        type_,
        secular: None,
    };
    body.secular = small_secular(sys, &body);
    body
}

pub fn small_bodies(sys: &StarSystem, kind: SmallKind, range: Range<u64>) -> impl Iterator<Item = SmallBody> + '_ {
    range.map(move |i| small_body(sys, kind, i))
}

/// Heliocentric position, AU: Kepler motion on the secularly precessing orbit (p2 7.12); the
/// small body's mass is ignored.
pub fn small_body_position(sys: &StarSystem, b: &SmallBody, t_yr: f64) -> [f64; 3] {
    small_position_tol(sys, b, t_yr, 1e-13)
}

pub(crate) fn small_mean_motion(sys: &StarSystem, b: &SmallBody) -> f64 {
    math::sqrt(MU_SUN * sys.star.mass_msun / (b.a_au * b.a_au * b.a_au))
}

pub(crate) fn small_position_tol(sys: &StarSystem, b: &SmallBody, t_yr: f64, tol: f64) -> [f64; 3] {
    if b.secular.is_none() {
        let mean = b.m0_deg * DEG + small_mean_motion(sys, b) * (t_yr - b.epoch_yr);
        return position_raw(b.a_au, b.e, b.i_deg * DEG, b.node_deg * DEG, b.argp_deg * DEG, mean, tol);
    }
    let el = small_body_elements(sys, b, t_yr);
    position_raw(el.a, el.e, el.inc, el.node, el.argp, el.mean_anomaly, tol)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orbits::system::solar_system;
    use crate::util::v3;

    #[test]
    fn counts_and_rates() {
        assert!((count_larger(SmallKind::Nea, 1.0) - 950.0).abs() < 1e-9);
        assert!((count_larger(SmallKind::Asteroid, 100.0) - 200.0).abs() < 1e-9);
        assert_eq!(count_larger(SmallKind::Nea, 35.0), 0.0);
        // p2 7.7: continuous at the top, extrapolated below the first anchor.
        assert!(count_larger(SmallKind::Nea, 34.999) < 0.01);
        assert!(count_larger(SmallKind::Nea, 0.1) > 2.5e4);
        let one = math::log10(1.0 / impact_rate_per_year(1.0).unwrap());
        let ten = math::log10(1.0 / impact_rate_per_year(10.0).unwrap());
        assert!((one - 5.8).abs() < 0.4 && (ten - 8.0).abs() < 0.3);
        assert!(impact_rate_per_year(0.0).is_err());
    }

    #[test]
    fn small_bodies_precess_secularly() {
        let sys = solar_system();
        // A Ceres-like asteroid: a = 2.77 AU, e = 0.08, I = 10.6 deg.
        let mut b = small_body(&sys, SmallKind::Asteroid, 5);
        b.a_au = 2.767;
        b.e = 0.0785;
        b.i_deg = 10.6;
        b.secular = small_secular(&sys, &b);
        let s = b.secular.clone().expect("asteroids are perturbed");
        let a_arcsec = s.a_rad_yr / crate::orbits::consts::ARCSEC;
        // Linear theory for a = 2.77 AU gives g ~ 40-60 "/yr (Ceres' proper g is 54 "/yr).
        assert!(a_arcsec > 30.0 && a_arcsec < 80.0, "{a_arcsec}");
        assert_eq!(s.b_rad_yr, -s.a_rad_yr);
        // Forced eccentricity of the inner main belt from Jupiter's and Saturn's modes: a few 1e-2.
        let forced: f64 = s.forced_e.iter().map(|(_, c)| c.abs()).sum();
        assert!(forced > 0.01 && forced < 0.2, "{forced}");
        // At the epoch the elements are the catalogue ones.
        let el0 = small_body_elements(&sys, &b, b.epoch_yr);
        assert!((el0.e - b.e).abs() < 1e-12 && (el0.inc - b.i_deg * DEG).abs() < 1e-12);
        let mut flat = b.clone();
        flat.secular = None;
        let d0 = v3::norm(v3::sub(small_body_position(&sys, &b, 0.0), small_body_position(&sys, &flat, 0.0)));
        assert!(d0 < 1e-12, "{d0}");
        // After one free period/4 the perihelion has turned by ~90 deg while a stays fixed.
        let quarter = 0.25 * TWO_PI / s.a_rad_yr;
        let el = small_body_elements(&sys, &b, quarter);
        assert_eq!(el.a, b.a_au);
        let turned = crate::util::wrap_pi(el.varpi - el0.varpi).abs();
        assert!(turned > 0.5, "{turned}");
        // The node regresses.
        let el_small = small_body_elements(&sys, &b, 1000.0);
        assert!(crate::util::wrap_pi(el_small.node - el0.node) < 0.0);
        // Oort comets are outside the theory.
        assert!(small_body(&sys, SmallKind::Oort, 1).secular.is_none());
        // Pure function of (system, family, index).
        assert_eq!(small_body(&sys, SmallKind::Nea, 9), small_body(&sys, SmallKind::Nea, 9));
    }

    #[test]
    fn bodies_are_sane_and_order_independent() {
        let sys = solar_system();
        for kind in SmallKind::ALL {
            for b in small_bodies(&sys, kind, 0..300) {
                assert!((0.0..1.0).contains(&b.e), "{}", b.id);
                let r = v3::norm(small_body_position(&sys, &b, 37.5));
                // The orbit precesses: within the secular bounds of q and Q.
                assert!(r >= b.perihelion_min_au() - 1e-9 && r <= b.aphelion_max_au() + 1e-9, "{}", b.id);
            }
        }
        let a = small_body(&sys, SmallKind::Nea, 77);
        let _ = small_body(&sys, SmallKind::Nea, 3);
        assert_eq!(a, small_body(&sys, SmallKind::Nea, 77));
        let giant = sys.belts.asteroid.giant_a;
        let res = giant * math::powf(3.0, -2.0 / 3.0);
        let mut big1 = 0;
        let mut big10 = 0;
        for b in small_bodies(&sys, SmallKind::Asteroid, 0..20000) {
            if b.index < 3000 {
                assert!((b.a_au - res).abs() >= 0.01 * res, "in 3:1 gap");
            }
            big1 += (b.diameter_km > 1.0) as u32;
            big10 += (b.diameter_km > 10.0) as u32;
        }
        let ratio = big1 as f64 / big10.max(1) as f64;
        assert!(ratio > 90.0 && ratio < 200.0, "{ratio}");
    }
}
