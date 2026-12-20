//! MOID and close-approach search with a no-miss guarantee (p2 3.13-3.15): the step never exceeds
//! what the largest possible relative speed allows.

use super::consts::{AU_KM, AU_YR_TO_KMS, DEG, G_SI, MU_SUN, TWO_PI};
use super::kepler::{kepler_raw, orbit_frame, OrbitShape};
use super::small::{small_bodies, small_body_elements, small_body_position, small_mean_motion, SmallBody, SmallKind};
use super::system::{Detail, StarSystem};
use crate::error::{AstroError, AstroResult};
use crate::util::{v3, Complex};
use serde::{Deserialize, Serialize};
use we_core::math;

const GOLD: f64 = 0.618_033_988_749_894_8;
pub const FREEZE_YR: f64 = 20.0;
/// Margin for the target's secular drift while frozen.
pub const FAST_GUARD_AU: f64 = 0.004;
/// Below half the period of the Earth's wobble around the barycentre.
pub const REFINE_STEP_YR: f64 = 0.002;
pub const REFINE_MINIMA: usize = 12;
pub const MOID_EPOCH_YR: f64 = 1000.0;
pub const MOID_MAX_EPOCHS: usize = 41;

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoidResult {
    pub dist_au: f64,
    /// Eccentric anomalies of the closest points, [0, 2 pi).
    pub u1: f64,
    pub u2: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approach {
    pub body: String,
    pub target: String,
    pub t_yr: f64,
    pub dist_au: f64,
    pub dist_km: f64,
    /// Unperturbed relative speed (~ v_infinity).
    pub v_rel_kms: f64,
    pub capture_radius_km: f64,
    pub impact: bool,
    pub diameter_km: f64,
    pub mass_kg: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hazard {
    pub body: String,
    pub moid_au: f64,
    pub diameter_km: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HazardScan {
    pub target: String,
    pub scanned: u64,
    /// Sorted (moid, body).
    pub hazardous: Vec<Hazard>,
    /// Sorted (t, body).
    pub approaches: Vec<Approach>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HazardQuery {
    /// None: the home planet.
    pub target: Option<String>,
    pub t_start_yr: f64,
    pub t_end_yr: f64,
    pub kind: SmallKind,
    pub start: u64,
    pub count: u64,
    pub moid_limit_au: f64,
    pub threshold_au: f64,
    pub min_diameter_km: f64,
}

impl Default for HazardQuery {
    fn default() -> HazardQuery {
        HazardQuery { target: None, t_start_yr: 0.0, t_end_yr: 100.0, kind: SmallKind::Nea, start: 0, count: 1000, moid_limit_au: 0.05, threshold_au: 0.05, min_diameter_km: 0.14 }
    }
}

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = v3::sub(a, b);
    v3::dot(d, d)
}

/// Golden-section minimiser; returns (x, f) of the better interior point.
pub fn golden(f: &mut dyn FnMut(f64) -> f64, mut lo: f64, mut hi: f64, iterations: usize) -> (f64, f64) {
    let mut c = hi - GOLD * (hi - lo);
    let mut d = lo + GOLD * (hi - lo);
    let (mut fc, mut fd) = (f(c), f(d));
    for _ in 0..iterations {
        if fc < fd {
            hi = d;
            d = c;
            fd = fc;
            c = hi - GOLD * (hi - lo);
            fc = f(c);
        } else {
            lo = c;
            c = d;
            fc = fd;
            d = lo + GOLD * (hi - lo);
            fd = f(d);
        }
    }
    if fc < fd {
        (c, fc)
    } else {
        (d, fd)
    }
}

struct EccCurve {
    a: f64,
    e: f64,
    b: f64,
    p: [f64; 3],
    q: [f64; 3],
}

impl EccCurve {
    fn new(s: &OrbitShape) -> EccCurve {
        let (p, q) = orbit_frame(s.inc, s.node, s.argp);
        EccCurve { a: s.a, e: s.e, b: s.a * math::sqrt((1.0 - s.e * s.e).max(0.0)), p, q }
    }
    fn point(&self, u: f64) -> [f64; 3] {
        let (x, y) = (self.a * (math::cos(u) - self.e), self.b * math::sin(u));
        [self.p[0] * x + self.q[0] * y, self.p[1] * x + self.q[1] * y, self.p[2] * x + self.q[2] * y]
    }
}

struct TrueCurve {
    e: f64,
    semi: f64,
    p: [f64; 3],
    q: [f64; 3],
}

impl TrueCurve {
    fn new(s: &OrbitShape) -> TrueCurve {
        let (p, q) = orbit_frame(s.inc, s.node, s.argp);
        TrueCurve { e: s.e, semi: s.a * (1.0 - s.e * s.e), p, q }
    }
    fn point(&self, f: f64) -> [f64; 3] {
        let (cf, sf) = (math::cos(f), math::sin(f));
        let r = self.semi / (1.0 + self.e * cf);
        let (x, y) = (r * cf, r * sf);
        [self.p[0] * x + self.q[0] * y, self.p[1] * x + self.q[1] * y, self.p[2] * x + self.q[2] * y]
    }
}

fn true_to_ecc(f: f64, e: f64) -> f64 {
    math::atan2(math::sqrt(1.0 - e * e) * math::sin(f), e + math::cos(f))
}

/// Minimum distance between two ellipses, AU (360 samples along the more eccentric orbit's true anomaly).
pub fn moid(el1: &OrbitShape, el2: &OrbitShape) -> MoidResult {
    moid_samples(el1, el2, 360)
}

pub fn moid_samples(el1: &OrbitShape, el2: &OrbitShape, samples: usize) -> MoidResult {
    if el2.e > el1.e {
        let r = moid_samples(el2, el1, samples);
        return MoidResult { dist_au: r.dist_au, u1: r.u2, u2: r.u1 };
    }
    let c1 = TrueCurve::new(el1);
    let c2 = EccCurve::new(el2);
    let project = |pt: [f64; 3]| -> f64 {
        let x = v3::dot(pt, c2.p);
        let y = v3::dot(pt, c2.q);
        math::atan2(y / c2.b, (x + c2.a * c2.e) / c2.a)
    };
    let nearest_u2 = |pt: [f64; 3], iters: usize| -> (f64, f64) {
        let mut u = project(pt);
        if c2.e >= 0.3 {
            // A long second orbit: the projection may point to the wrong branch.
            let mut best = (f64::INFINITY, u);
            for k in 0..16 {
                let w = u + TWO_PI * k as f64 / 16.0;
                let d = dist2(pt, c2.point(w));
                if d < best.0 {
                    best = (d, w);
                }
            }
            u = best.1;
        }
        golden(&mut |w| dist2(pt, c2.point(w)), u - 0.35, u + 0.35, iters)
    };
    let step = TWO_PI / samples as f64;
    let values: Vec<(f64, f64, f64)> = (0..samples)
        .map(|i| {
            let f1 = i as f64 * step;
            let pt = c1.point(f1);
            if c2.e < 0.3 {
                let u2 = project(pt);
                (dist2(pt, c2.point(u2)), f1, u2)
            } else {
                let (u2, d2) = nearest_u2(pt, 14);
                (d2, f1, u2)
            }
        })
        .collect();
    let mut cands: Vec<(f64, f64, f64)> = (0..samples)
        .filter(|&i| values[i].0 <= values[(i + samples - 1) % samples].0 && values[i].0 <= values[(i + 1) % samples].0)
        .map(|i| values[i])
        .collect();
    cands.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut best = (f64::INFINITY, 0.0, 0.0);
    for &(_, f0, _) in cands.iter().take(6) {
        let mut f1 = f0;
        for span in [step, step / 12.0] {
            f1 = golden(&mut |w| nearest_u2(c1.point(w), 12).1, f1 - span, f1 + span, 14).0;
        }
        let mut width = step / 40.0;
        let mut u2 = nearest_u2(c1.point(f1), 24).0;
        let mut d2 = dist2(c1.point(f1), c2.point(u2));
        for _ in 0..4 {
            let fixed2 = c2.point(u2);
            (f1, _) = golden(&mut |w| dist2(c1.point(w), fixed2), f1 - width, f1 + width, 24);
            let fixed1 = c1.point(f1);
            (u2, d2) = golden(&mut |w| dist2(fixed1, c2.point(w)), u2 - width, u2 + width, 24);
            width *= 0.5;
        }
        if d2 < best.0 {
            best = (d2, f1, u2);
        }
    }
    MoidResult { dist_au: math::sqrt(best.0), u1: crate::util::wrap_2pi(true_to_ecc(best.1, el1.e)), u2: crate::util::wrap_2pi(best.2) }
}

pub fn body_shape(b: &SmallBody) -> OrbitShape {
    OrbitShape { a: b.a_au, e: b.e, inc: b.i_deg * DEG, node: b.node_deg * DEG, argp: b.argp_deg * DEG }
}

/// \[NEW\] Orbit shape of a small body at t, with its secular perturbation (p2 7.12).
pub fn body_shape_at(sys: &StarSystem, b: &SmallBody, t_yr: f64) -> OrbitShape {
    small_body_elements(sys, b, t_yr).shape()
}

fn max_speed(a: f64, e: f64, mu: f64) -> f64 {
    math::sqrt(mu * (1.0 + e) / (a * (1.0 - e)))
}

struct FastOrbit {
    curve: EccCurve,
    mean0: f64,
    n: f64,
    epoch: f64,
}

impl FastOrbit {
    fn pos(&self, t: f64) -> [f64; 3] {
        self.curve.point(kepler_raw(self.mean0 + self.n * (t - self.epoch), self.curve.e, 1e-9))
    }
}

/// Every pass of the body closer than `threshold_au` to a planet in [t0, t1) (p2 3.14).
pub fn close_approaches(sys: &StarSystem, body: &SmallBody, target: &str, t0: f64, t1: f64, threshold_au: f64) -> AstroResult<Vec<Approach>> {
    if !(threshold_au > 0.0) || !threshold_au.is_finite() {
        return Err(AstroError::BadParam("threshold must be positive"));
    }
    crate::error::number("t0", t0)?;
    crate::error::number("t1", t1)?;
    if t1 <= t0 {
        return Ok(Vec::new());
    }
    let planet = sys.planet(target)?.clone();
    let mu = MU_SUN * sys.star.mass_msun;
    let e_now = sys.planet_elements(target, t0, Detail::Fine)?.e.max(sys.planet_elements(target, t1, Detail::Fine)?.e);
    // Margin for the secular growth of e and the barycentric wobble.
    let e_t = (planet.e.max(e_now) + 0.03).min(0.5);
    let vmax = max_speed(body.a_au, body.e_max(), mu) + max_speed(planet.a_au, e_t, mu);
    let report = threshold_au;
    let radius_km = sys.radius_at(target, t0)?;
    let threshold = threshold_au.max(3.0 * radius_km / AU_KM);
    let min_step = (2e-5_f64).min(threshold / vmax / 8.0);
    let mut guard = FAST_GUARD_AU;
    if planet.barycenter {
        for m in sys.moons.iter().filter(|m| m.parent == target) {
            guard += m.mass_kg / (planet.mass_kg + m.mass_kg) * m.a_km / AU_KM;
        }
    }
    // The body's orbit precesses (p2 7.12): it is frozen with the target, at fixed mean longitude,
    // and the guard grows by how far the orbit can move within one freeze.
    guard += body.drift_au_per_yr() * FREEZE_YR;
    let n_body = small_mean_motion(sys, body);
    let freeze_body = |t: f64| -> FastOrbit {
        let el = small_body_elements(sys, body, t);
        FastOrbit { curve: EccCurve::new(&el.shape()), mean0: el.mean_anomaly, n: n_body, epoch: t }
    };
    let mut body_fast = freeze_body(t0);
    let dist = |t: f64| -> f64 {
        match sys.position(target, t, Detail::Fine) {
            Ok(p) => math::sqrt(dist2(small_body_position(sys, body, t), p)),
            Err(_) => f64::INFINITY,
        }
    };
    let mut out = Vec::new();
    let mut target_fast: Option<FastOrbit> = None;
    let (mut shell_lo, mut shell_hi, mut frozen_until) = (0.0, 0.0, t0);
    let limit = threshold + guard;
    let mut t = t0;
    while t < t1 {
        if target_fast.is_none() || t >= frozen_until {
            if !sys.alive(target, t) {
                break;
            }
            let el = sys.planet_elements(target, t, Detail::Fine)?;
            target_fast = Some(FastOrbit { curve: EccCurve::new(&el.shape()), mean0: el.mean_anomaly, n: sys.mean_motion_rad_yr(target, t)?, epoch: t });
            body_fast = freeze_body(t);
            shell_lo = el.a * (1.0 - el.e);
            shell_hi = el.a * (1.0 + el.e);
            frozen_until = t + FREEZE_YR;
        }
        let pb = body_fast.pos(t);
        let rb = v3::norm(pb);
        let gap = (rb - shell_hi).max(shell_lo - rb);
        if gap > limit {
            t += min_step.max((gap - limit) / vmax);
            continue;
        }
        let approx = math::sqrt(dist2(pb, target_fast.as_ref().map(|f| f.pos(t)).unwrap_or(pb)));
        if approx > limit {
            t += min_step.max((approx - limit) / vmax);
            continue;
        }
        let d = dist(t);
        if d > threshold {
            t += min_step.max((d - threshold) / vmax);
            continue;
        }
        let enter = t;
        let scan = min_step.max(threshold / vmax / 8.0);
        while t < t1 && dist(t) <= threshold {
            t += scan;
        }
        let leave = t.min(t1);
        let row = refine(sys, body, target, enter, leave, &dist)?;
        if row.dist_au <= report || row.impact {
            out.push(row);
        }
        t = leave + min_step;
    }
    Ok(out)
}

fn refine(sys: &StarSystem, body: &SmallBody, target: &str, lo: f64, hi: f64, dist: &dyn Fn(f64) -> f64) -> AstroResult<Approach> {
    // A long zone has several minima (orbit, barycentric wobble): grid no coarser than 0.002 yr.
    let span = hi - lo;
    let count = (f64::ceil(span / REFINE_STEP_YR) as usize).clamp(24, 20000);
    let times: Vec<f64> = (0..=count).map(|i| lo + span * i as f64 / count as f64).collect();
    let values: Vec<f64> = times.iter().map(|&x| dist(x)).collect();
    let mut minima: Vec<usize> = (0..=count).filter(|&i| (i == 0 || values[i] <= values[i - 1]) && (i == count || values[i] <= values[i + 1])).collect();
    minima.sort_by(|&a, &b| values[a].total_cmp(&values[b]).then(a.cmp(&b)));
    let width = span / count as f64;
    let (mut t_min, mut d_min) = (times[minima[0]], values[minima[0]]);
    for &i in minima.iter().take(REFINE_MINIMA) {
        let (x, v) = golden(&mut |w| dist(w), lo.max(times[i] - width), hi.min(times[i] + width), 44);
        if v < d_min {
            t_min = x;
            d_min = v;
        }
    }
    let h = 1e-5;
    let (a1, a2) = (small_body_position(sys, body, t_min - h), small_body_position(sys, body, t_min + h));
    let (b1, b2) = (sys.position(target, t_min - h, Detail::Fine)?, sys.position(target, t_min + h, Detail::Fine)?);
    let vrel = v3::norm(v3::sub(v3::sub(a2, a1), v3::sub(b2, b1))) / (2.0 * h);
    let v_kms = vrel * AU_YR_TO_KMS;
    let r_km = sys.radius_at(target, t_min)?;
    let m = sys.mass_at(target, t_min)?;
    let v_esc = math::sqrt(2.0 * G_SI * m / (r_km * 1000.0)) / 1000.0;
    // Opik gravitational focusing.
    let capture = r_km * math::sqrt(1.0 + (v_esc / v_kms.max(1e-6)) * (v_esc / v_kms.max(1e-6)));
    let miss = d_min * AU_KM;
    Ok(Approach {
        body: body.id.clone(),
        target: target.to_string(),
        t_yr: t_min,
        dist_au: d_min,
        dist_km: miss,
        v_rel_kms: v_kms,
        capture_radius_km: capture,
        impact: miss <= capture,
        diameter_km: body.diameter_km,
        mass_kg: body.mass_kg,
    })
}

fn orbit_epochs(sys: &StarSystem, target: &str, t0: f64, t1: f64) -> AstroResult<(Vec<super::kepler::Elements>, f64)> {
    let span = (t1 - t0).max(0.0);
    let count = (f64::ceil(span / MOID_EPOCH_YR) as usize + 1).clamp(3, MOID_MAX_EPOCHS);
    let els = (0..count).map(|i| sys.planet_elements(target, t0 + span * i as f64 / (count - 1) as f64, Detail::Fine)).collect::<AstroResult<Vec<_>>>()?;
    let mut drift: f64 = 0.0;
    for w in els.windows(2) {
        let (x, y) = (w[0], w[1]);
        let dz = (Complex::from_polar(x.e, x.varpi) - Complex::from_polar(y.e, y.varpi)).abs();
        let di = (Complex::from_polar(math::sin(x.inc / 2.0), x.node) - Complex::from_polar(math::sin(y.inc / 2.0), y.node)).abs();
        drift = drift.max(2.0 * x.a * dz + 4.0 * x.a * di + (x.a - y.a).abs());
    }
    Ok((els, drift))
}

/// Target-orbit context shared by every body of a hazard scan.
struct ScanContext {
    target: String,
    els: Vec<super::kepler::Elements>,
    drift: f64,
    q_t: f64,
    big_q_t: f64,
    times: Vec<f64>,
    step: f64,
}

fn scan_context(sys: &StarSystem, q: &HazardQuery) -> AstroResult<ScanContext> {
    let target = q.target.clone().unwrap_or_else(|| sys.home.clone());
    let (els, drift) = orbit_epochs(sys, &target, q.t_start_yr, q.t_end_yr)?;
    let q_t = els.iter().map(|x| x.a * (1.0 - x.e)).fold(f64::INFINITY, f64::min);
    let big_q_t = els.iter().map(|x| x.a * (1.0 + x.e)).fold(0.0, f64::max);
    let span = (q.t_end_yr - q.t_start_yr).max(0.0);
    let step = span / (els.len() - 1).max(1) as f64;
    let times: Vec<f64> = (0..els.len()).map(|i| q.t_start_yr + step * i as f64).collect();
    Ok(ScanContext { target, els, drift, q_t, big_q_t, times, step })
}

/// Scan bodies `range` of the query's family: hazards and passes in index order (unsorted).
fn scan_range(sys: &StarSystem, q: &HazardQuery, cx: &ScanContext, range: std::ops::Range<u64>) -> AstroResult<(Vec<Hazard>, Vec<Approach>)> {
    let limit = q.moid_limit_au.max(q.threshold_au);
    let wide = limit + cx.drift;
    let mid = cx.els.len() / 2;
    let mut hazardous = Vec::new();
    let mut passes = Vec::new();
    for body in small_bodies(sys, q.kind, range) {
        if body.diameter_km < q.min_diameter_km || !sys.small_body_alive(&body.id, q.t_start_yr) {
            continue;
        }
        if body.perihelion_min_au() > cx.big_q_t + wide || body.aphelion_max_au() < cx.q_t - wide {
            continue;
        }
        // Both orbits move between epochs: the margin is the target's drift plus the body's.
        let drift_all = cx.drift + body.drift_au_per_yr() * cx.step;
        // The middle epoch first: beyond the whole drift margin the body cannot become hazardous.
        let middle = moid(&body_shape_at(sys, &body, cx.times[mid]), &cx.els[mid].shape()).dist_au;
        if middle > limit + drift_all * (mid as f64 + 1.0) {
            continue;
        }
        let m = cx
            .els
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != mid)
            .map(|(i, x)| moid(&body_shape_at(sys, &body, cx.times[i]), &x.shape()).dist_au)
            .fold(middle, f64::min);
        if m <= q.moid_limit_au {
            hazardous.push(Hazard { body: body.id.clone(), moid_au: m, diameter_km: body.diameter_km });
        }
        if m <= q.threshold_au + drift_all {
            passes.extend(close_approaches(sys, &body, &cx.target, q.t_start_yr, q.t_end_yr, q.threshold_au)?);
        }
    }
    Ok((hazardous, passes))
}

fn finish_scan(cx: ScanContext, q: &HazardQuery, mut hazardous: Vec<Hazard>, mut passes: Vec<Approach>) -> HazardScan {
    hazardous.sort_by(|a, b| a.moid_au.total_cmp(&b.moid_au).then_with(|| a.body.cmp(&b.body)));
    passes.sort_by(|a, b| a.t_yr.total_cmp(&b.t_yr).then_with(|| a.body.cmp(&b.body)));
    HazardScan { target: cx.target, scanned: q.count, hazardous, approaches: passes }
}

/// Hazardous bodies and their passes; the result does not depend on query order (p2 3.15).
pub fn scan_hazards(sys: &StarSystem, q: &HazardQuery) -> AstroResult<HazardScan> {
    let cx = scan_context(sys, q)?;
    let (h, p) = scan_range(sys, q, &cx, q.start..q.start + q.count)?;
    Ok(finish_scan(cx, q, h, p))
}

/// \[NEW\] (p2 8 performance) [`scan_hazards`] split over `threads` scoped OS threads (std only;
/// rayon is not a workspace dependency). The body range is cut into contiguous chunks whose
/// results are joined in index order before the final sort, so the result, and the first error
/// reported, are identical to the serial scan for any thread count.
pub fn scan_hazards_parallel(sys: &StarSystem, q: &HazardQuery, threads: usize) -> AstroResult<HazardScan> {
    let threads = threads.clamp(1, 64) as u64;
    if threads == 1 || q.count < 2 * threads {
        return scan_hazards(sys, q);
    }
    let cx = scan_context(sys, q)?;
    let chunk = q.count.div_ceil(threads);
    let ranges: Vec<std::ops::Range<u64>> =
        (0..threads).map(|k| (q.start + k * chunk)..(q.start + ((k + 1) * chunk).min(q.count))).filter(|r| r.start < r.end).collect();
    let parts: Vec<AstroResult<(Vec<Hazard>, Vec<Approach>)>> = std::thread::scope(|scope| {
        let cx = &cx;
        let handles: Vec<_> = ranges.into_iter().map(|r| scope.spawn(move || scan_range(sys, q, cx, r))).collect();
        handles.into_iter().map(|h| h.join().unwrap_or(Err(AstroError::BadParam("hazard scan worker panicked")))).collect()
    });
    let mut hazardous = Vec::new();
    let mut passes = Vec::new();
    for part in parts {
        let (h, p) = part?;
        hazardous.extend(h);
        passes.extend(p);
    }
    Ok(finish_scan(cx, q, hazardous, passes))
}
