//! \[NEW\] Native N-body integration (feature "nbody", p2 3.18 and 8): a Wisdom-Holman map in
//! democratic heliocentric coordinates (WHFast-equivalent kick-drift-kick, Kepler drift by
//! universal variables) and an adaptive Dormand-Prince 5(4) integrator for close or exact work.
//! Uses: calibration of mean motions, stability validation, and an N-body ephemeris.

use super::consts::{DEG, G_SI, MU_SUN, TWO_PI, YEAR_S, AU_M};
use super::kepler::{state_to_elements, StateVec};
use super::observe::Ephemeris;
use super::system::{Detail, StarSystem};
use crate::error::{AstroError, AstroResult};
use crate::util::{v3, wrap_pi};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::math;

type V = [f64; 3];

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Integrator {
    /// Symplectic Wisdom-Holman, fixed step.
    WisdomHolman,
    /// Adaptive Dormand-Prince 5(4), finishes exactly on the requested times.
    DormandPrince,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NBodyOpts {
    pub integrator: Integrator,
    /// None: period of a circular orbit at the innermost pericentre / 20 (p2 7.2 fixed). The
    /// fixed-step integrator rejects a step below the resolution of f64 at the times of the run.
    pub dt_yr: Option<f64>,
    /// Relative tolerance of the adaptive integrator (finite and > 0).
    pub tolerance: f64,
    /// Scale of each planet's initial semi-major axis (calibration), finite and > 0. Every key
    /// must name a planet of the system; a planet without a key is not scaled.
    pub a_scale: BTreeMap<String, f64>,
    /// Start time of the integration (years from J2000).
    pub t0_yr: f64,
}

impl Default for NBodyOpts {
    fn default() -> NBodyOpts {
        NBodyOpts { integrator: Integrator::WisdomHolman, dt_yr: None, tolerance: 1e-10, a_scale: BTreeMap::new(), t0_yr: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NBodyFrame {
    pub t_yr: f64,
    /// Heliocentric states by planet, in system order.
    pub states: Vec<StateVec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NBodyResult {
    pub names: Vec<String>,
    pub frames: Vec<NBodyFrame>,
    /// |E - E0| / |E0| at the last frame.
    pub energy_error: f64,
    pub dt_yr: f64,
}

/// Heliocentric coordinates Q, barycentric velocities V.
#[derive(Clone, Debug)]
struct Dh {
    gm_star: f64,
    gm: Vec<f64>,
    q: Vec<V>,
    v: Vec<V>,
}

fn stumpff(z: f64) -> (f64, f64) {
    if z > 1e-6 {
        let s = math::sqrt(z);
        ((1.0 - math::cos(s)) / z, (s - math::sin(s)) / (s * z))
    } else if z < -1e-6 {
        let s = math::sqrt(-z);
        ((math::cosh(s) - 1.0) / -z, (math::sinh(s) - s) / (s * -z))
    } else {
        (0.5 - z / 24.0 + z * z / 720.0, 1.0 / 6.0 - z / 120.0 + z * z / 5040.0)
    }
}

/// Two-body drift of (r, v) by dt under mu: universal variables with f and g functions.
pub fn kepler_drift(r0: V, v0: V, mu: f64, dt: f64) -> (V, V) {
    let r0n = v3::norm(r0);
    let vr0 = v3::dot(r0, v0) / r0n;
    let alpha = 2.0 / r0n - v3::dot(v0, v0) / mu;
    let sq = math::sqrt(mu);
    let mut chi = if alpha > 0.0 { sq * dt * alpha } else { sq * dt / r0n };
    for _ in 0..60 {
        let z = alpha * chi * chi;
        let (c, s) = stumpff(z);
        let f = r0n * vr0 / sq * chi * chi * c + (1.0 - alpha * r0n) * chi * chi * chi * s + r0n * chi - sq * dt;
        let df = r0n * vr0 / sq * chi * (1.0 - z * s) + (1.0 - alpha * r0n) * chi * chi * c + r0n;
        let step = f / df;
        chi -= step;
        if step.abs() <= 1e-14 * chi.abs().max(1e-12) {
            break;
        }
    }
    let z = alpha * chi * chi;
    let (c, s) = stumpff(z);
    let f = 1.0 - chi * chi / r0n * c;
    let g = dt - chi * chi * chi / sq * s;
    let r = v3::add(v3::scale(r0, f), v3::scale(v0, g));
    let rn = v3::norm(r);
    let fdot = sq / (rn * r0n) * (alpha * chi * chi * chi * s - chi);
    let gdot = 1.0 - chi * chi / rn * c;
    (r, v3::add(v3::scale(r0, fdot), v3::scale(v0, gdot)))
}

impl Dh {
    fn interaction_kick(&mut self, dt: f64) {
        let n = self.q.len();
        for i in 0..n {
            let mut a = [0.0; 3];
            for j in 0..n {
                if i != j {
                    let d = v3::sub(self.q[j], self.q[i]);
                    let r = v3::norm(d);
                    a = v3::add(a, v3::scale(d, self.gm[j] / (r * r * r)));
                }
            }
            self.v[i] = v3::add(self.v[i], v3::scale(a, dt));
        }
    }
    fn jump(&mut self, dt: f64) {
        let mut p = [0.0; 3];
        for (gm, v) in self.gm.iter().zip(&self.v) {
            p = v3::add(p, v3::scale(*v, *gm));
        }
        let shift = v3::scale(p, dt / self.gm_star);
        for q in self.q.iter_mut() {
            *q = v3::add(*q, shift);
        }
    }
    fn drift(&mut self, dt: f64) {
        for i in 0..self.q.len() {
            let (q, v) = kepler_drift(self.q[i], self.v[i], self.gm_star, dt);
            self.q[i] = q;
            self.v[i] = v;
        }
    }
    fn step(&mut self, dt: f64) {
        self.interaction_kick(dt / 2.0);
        self.jump(dt / 2.0);
        self.drift(dt);
        self.jump(dt / 2.0);
        self.interaction_kick(dt / 2.0);
    }
    fn sun_velocity(&self) -> V {
        let mut p = [0.0; 3];
        for (gm, v) in self.gm.iter().zip(&self.v) {
            p = v3::add(p, v3::scale(*v, *gm));
        }
        v3::scale(p, -1.0 / self.gm_star)
    }
    fn energy(&self) -> f64 {
        let vs = self.sun_velocity();
        let mut e = 0.5 * self.gm_star * v3::dot(vs, vs);
        for i in 0..self.q.len() {
            e += 0.5 * self.gm[i] * v3::dot(self.v[i], self.v[i]) - self.gm_star * self.gm[i] / v3::norm(self.q[i]);
            for j in i + 1..self.q.len() {
                e -= self.gm[i] * self.gm[j] / v3::norm(v3::sub(self.q[i], self.q[j]));
            }
        }
        e
    }
    /// [`Dh::energy`], or an error if the energy or any coordinate is not finite.
    fn finite_energy(&self) -> AstroResult<f64> {
        let e = self.energy();
        if e.is_finite() && self.q.iter().chain(&self.v).flatten().all(|x| x.is_finite()) {
            Ok(e)
        } else {
            Err(AstroError::BadParam("the N-body state is not finite"))
        }
    }
    fn helio(&self) -> Vec<StateVec> {
        let vs = self.sun_velocity();
        self.q.iter().zip(&self.v).map(|(q, v)| StateVec { r: *q, v: v3::sub(*v, vs) }).collect()
    }
}

fn initial_states(sys: &StarSystem, opts: &NBodyOpts) -> AstroResult<(Vec<String>, Vec<f64>, Vec<StateVec>)> {
    for (name, &scale) in &opts.a_scale {
        sys.planet(name)?;
        crate::error::positive("a_scale", scale)?;
    }
    let mut names = Vec::new();
    let mut gm = Vec::new();
    let mut states = Vec::new();
    for p in &sys.planets {
        if !sys.alive(&p.name, opts.t0_yr) {
            continue;
        }
        let mut el = sys.planet_elements(&p.name, opts.t0_yr, Detail::Fine)?;
        if let Some(scale) = opts.a_scale.get(&p.name) {
            // Checked again: the product can overflow or underflow.
            el.a = crate::error::positive("a_scale", el.a * scale)?;
        }
        let m = sys.mass_at(&p.name, opts.t0_yr)? / p.mass_kg * p.mass_msun;
        states.push(super::kepler::orbit_state(&el, MU_SUN * (sys.star.mass_msun + m)));
        names.push(p.name.clone());
        gm.push(MU_SUN * m);
    }
    if names.is_empty() {
        return Err(AstroError::BadParam("no planets to integrate"));
    }
    Ok((names, gm, states))
}

/// An error if a planet has no elliptic orbit: the step would not resolve it.
fn default_dt(sys: &StarSystem, states: &[StateVec]) -> AstroResult<f64> {
    let mu = MU_SUN * sys.star.mass_msun;
    let mut q_min = f64::INFINITY;
    for s in states {
        let e = state_to_elements(s, mu)?;
        q_min = q_min.min(e.a * (1.0 - e.e));
    }
    Ok(TWO_PI * math::sqrt(q_min * q_min * q_min / mu) / 20.0)
}

/// Heliocentric accelerations of all planets (direct N-body in heliocentric form).
fn helio_accel(gm_star: f64, gm: &[f64], r: &[V]) -> Vec<V> {
    let n = r.len();
    (0..n)
        .map(|i| {
            let ri = v3::norm(r[i]);
            let mut a = v3::scale(r[i], -(gm_star + gm[i]) / (ri * ri * ri));
            for j in 0..n {
                if i != j {
                    let d = v3::sub(r[j], r[i]);
                    let dn = v3::norm(d);
                    let rj = v3::norm(r[j]);
                    a = v3::add(a, v3::scale(d, gm[j] / (dn * dn * dn)));
                    a = v3::sub(a, v3::scale(r[j], gm[j] / (rj * rj * rj)));
                }
            }
            a
        })
        .collect()
}

/// Trial steps (accepted or not) one [`dormand_prince`] call may take.
const DP_MAX_STEPS: u64 = 10_000_000;
const DP_STEP_LIMIT: AstroError = AstroError::BadParam("integration step limit reached before the end time");
const DP_UNDERFLOW: AstroError = AstroError::BadParam("integration step underflow: singular or non-finite state, or tolerance too small");

/// Generic adaptive Dormand-Prince 5(4) for y' = f(t, y) on [t0, t1]. Returns y(t1) and the
/// next step size to try. It is an error if t1 cannot be reached: the step underflows (a
/// singularity, a non-finite derivative or a tolerance below round-off) or the step limit runs out.
pub fn dormand_prince(f: &dyn Fn(f64, &[f64]) -> Vec<f64>, t0: f64, y0: &[f64], t1: f64, tol: f64, h0: f64) -> AstroResult<(Vec<f64>, f64)> {
    dormand_prince_limited(f, t0, y0, t1, tol, h0, DP_MAX_STEPS)
}

fn dormand_prince_limited(
    f: &dyn Fn(f64, &[f64]) -> Vec<f64>,
    t0: f64,
    y0: &[f64],
    t1: f64,
    tol: f64,
    h0: f64,
    max_steps: u64,
) -> AstroResult<(Vec<f64>, f64)> {
    const C: [f64; 7] = [0.0, 0.2, 0.3, 0.8, 8.0 / 9.0, 1.0, 1.0];
    const A: [[f64; 6]; 7] = [
        [0.0; 6],
        [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
        [3.0 / 40.0, 9.0 / 40.0, 0.0, 0.0, 0.0, 0.0],
        [44.0 / 45.0, -56.0 / 15.0, 32.0 / 9.0, 0.0, 0.0, 0.0],
        [19372.0 / 6561.0, -25360.0 / 2187.0, 64448.0 / 6561.0, -212.0 / 729.0, 0.0, 0.0],
        [9017.0 / 3168.0, -355.0 / 33.0, 46732.0 / 5247.0, 49.0 / 176.0, -5103.0 / 18656.0, 0.0],
        [35.0 / 384.0, 0.0, 500.0 / 1113.0, 125.0 / 192.0, -2187.0 / 6784.0, 11.0 / 84.0],
    ];
    const B5: [f64; 7] = [35.0 / 384.0, 0.0, 500.0 / 1113.0, 125.0 / 192.0, -2187.0 / 6784.0, 11.0 / 84.0, 0.0];
    const B4: [f64; 7] = [5179.0 / 57600.0, 0.0, 7571.0 / 16695.0, 393.0 / 640.0, -92097.0 / 339200.0, 187.0 / 2100.0, 1.0 / 40.0];
    let t0 = crate::error::number("t0", t0)?;
    let t1 = crate::error::number("t1", t1)?;
    let tol = crate::error::positive("tolerance", tol)?;
    let h0 = crate::error::number("h0", h0)?;
    let n = y0.len();
    let mut y = y0.to_vec();
    let mut t = t0;
    let dir = if t1 >= t0 { 1.0 } else { -1.0 };
    // The first step must advance t; from then on only the error control can make h underflow.
    let mut h = h0.abs().max(1e-12).max(4.0 * f64::EPSILON * t0.abs()) * dir;
    let mut steps = 0u64;
    while (t1 - t) * dir > 0.0 {
        if steps >= max_steps {
            return Err(DP_STEP_LIMIT);
        }
        steps += 1;
        if (t + h - t1) * dir > 0.0 {
            h = t1 - t;
        }
        if t + h == t {
            return Err(DP_UNDERFLOW);
        }
        let mut k: Vec<Vec<f64>> = Vec::with_capacity(7);
        for s in 0..7 {
            let mut ys = y.clone();
            for (r, kr) in k.iter().enumerate() {
                let a = A[s][r];
                if a != 0.0 {
                    for i in 0..n {
                        ys[i] += h * a * kr[i];
                    }
                }
            }
            k.push(f(t + C[s] * h, &ys));
        }
        let mut err: f64 = 0.0;
        let mut y5 = y.clone();
        for i in 0..n {
            let mut d5 = 0.0;
            let mut d4 = 0.0;
            for s in 0..7 {
                d5 += B5[s] * k[s][i];
                d4 += B4[s] * k[s][i];
            }
            y5[i] += h * d5;
            let scale = tol * (1.0 + y[i].abs().max(y5[i].abs()));
            let e = (h * (d5 - d4)).abs() / scale;
            // A non-finite trial is rejected and retried with a smaller step (f64::max drops a NaN).
            err = err.max(if e.is_nan() || !y5[i].is_finite() { f64::INFINITY } else { e });
        }
        if err <= 1.0 {
            t += h;
            y = y5;
        }
        let factor = if err > 0.0 { (0.9 * math::powf(err, -0.2)).clamp(0.2, 5.0) } else { 5.0 };
        h *= factor;
    }
    Ok((y, h.abs()))
}

fn pack(states: &[StateVec]) -> Vec<f64> {
    states.iter().flat_map(|s| s.r.iter().chain(&s.v).copied().collect::<Vec<_>>()).collect()
}

fn unpack(y: &[f64]) -> Vec<StateVec> {
    y.chunks(6).map(|c| StateVec { r: [c[0], c[1], c[2]], v: [c[3], c[4], c[5]] }).collect()
}

fn to_dh(gm_star: f64, gm: &[f64], states: &[StateVec]) -> Dh {
    let total: f64 = gm_star + gm.iter().sum::<f64>();
    let mut p = [0.0; 3];
    for (g, s) in gm.iter().zip(states) {
        p = v3::add(p, v3::scale(s.v, *g));
    }
    let vcm = v3::scale(p, 1.0 / total);
    Dh { gm_star, gm: gm.to_vec(), q: states.iter().map(|s| s.r).collect(), v: states.iter().map(|s| v3::sub(s.v, vcm)).collect() }
}

/// Integrate the planets of a system and report heliocentric states at the requested times
/// (sorted ascending, all >= t0). A state that stops being finite is an error, never a frame.
pub fn integrate_nbody(sys: &StarSystem, times: &[f64], opts: &NBodyOpts) -> AstroResult<NBodyResult> {
    let (names, gm, states) = initial_states(sys, opts)?;
    let gm_star = MU_SUN * sys.star.mass_msun;
    // The default step too: it underflows to 0 for an extremely small orbit.
    let dt = crate::error::positive("dt_yr", match opts.dt_yr {
        Some(d) => d,
        None => default_dt(sys, &states)?,
    })?;
    let tolerance = crate::error::positive("tolerance", opts.tolerance)?;
    if times.windows(2).any(|w| w[1] < w[0]) || times.iter().any(|t| !t.is_finite() || *t < opts.t0_yr) {
        return Err(AstroError::BadParam("times must be finite, sorted and >= t0"));
    }
    let e0 = to_dh(gm_star, &gm, &states).finite_energy()?;
    let mut frames = Vec::new();
    let mut e_last = e0;
    match opts.integrator {
        Integrator::WisdomHolman => {
            // Every t of the run lies in [t0, last time]. EPSILON * |t| is at least the spacing of
            // f64 at t, so a step dt > 0 of that size always advances t and the loop below ends.
            let t_max = times.last().map_or(0.0, |t| t.abs()).max(opts.t0_yr.abs());
            crate::error::in_range("dt_yr", dt, f64::EPSILON * t_max, f64::MAX)?;
            let mut dh = to_dh(gm_star, &gm, &states);
            let mut t = opts.t0_yr;
            for &target in times {
                while t + dt <= target {
                    dh.step(dt);
                    t += dt;
                }
                // Synchronise: a partial step to the exact output time on a copy.
                let mut out = dh.clone();
                if target > t {
                    out.step(target - t);
                }
                e_last = out.finite_energy()?;
                frames.push(NBodyFrame { t_yr: target, states: out.helio() });
            }
        }
        Integrator::DormandPrince => {
            let f = |_: f64, y: &[f64]| -> Vec<f64> {
                let st = unpack(y);
                let r: Vec<V> = st.iter().map(|s| s.r).collect();
                let a = helio_accel(gm_star, &gm, &r);
                st.iter().zip(&a).flat_map(|(s, a)| [s.v[0], s.v[1], s.v[2], a[0], a[1], a[2]]).collect()
            };
            let mut y = pack(&states);
            let mut t = opts.t0_yr;
            let mut h = dt / 4.0;
            for &target in times {
                if target > t {
                    let (ny, nh) = dormand_prince(&f, t, &y, target, tolerance, h)?;
                    y = ny;
                    h = nh;
                    t = target;
                }
                let st = unpack(&y);
                e_last = to_dh(gm_star, &gm, &st).finite_energy()?;
                frames.push(NBodyFrame { t_yr: target, states: st });
            }
        }
    }
    Ok(NBodyResult { names, frames, energy_error: ((e_last - e0) / e0).abs(), dt_yr: dt })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CalibOpts {
    pub iterations: usize,
    /// Integrated span, finite and > 0.
    pub span_yr: f64,
    pub frames: usize,
}

impl Default for CalibOpts {
    fn default() -> CalibOpts {
        CalibOpts { iterations: 4, span_yr: 2000.0, frames: 40 }
    }
}

/// \[NEW\] Least-squares rate of lambda(N-body) - lambda(model) per planet, rad/yr, from an
/// integration started on the model's mean elements with the given a-scales (unwrapped over
/// frames including (0, 0)). `c.span_yr` must be finite and > 0.
pub fn mean_longitude_drift(sys: &StarSystem, c: &CalibOpts, a_scale: &BTreeMap<String, f64>) -> AstroResult<BTreeMap<String, f64>> {
    let span_yr = crate::error::positive("span_yr", c.span_yr)?;
    let times: Vec<f64> = (1..=c.frames.max(2)).map(|i| span_yr * i as f64 / c.frames.max(2) as f64).collect();
    let opts = NBodyOpts { a_scale: a_scale.clone(), ..NBodyOpts::default() };
    let res = integrate_nbody(sys, &times, &opts)?;
    let mut out = BTreeMap::new();
    for (k, name) in res.names.iter().enumerate() {
        let p = sys.planet(name)?;
        let mu = MU_SUN * (sys.star.mass_msun + p.mass_msun);
        let mut xs = vec![0.0];
        let mut ys = vec![0.0];
        let mut prev = 0.0;
        let mut acc = 0.0;
        for f in &res.frames {
            let el = state_to_elements(&f.states[k], mu)?;
            let model = sys.planet_elements(name, f.t_yr, Detail::Fine)?;
            let d = wrap_pi(el.mean_anomaly + el.varpi - model.mean_anomaly - model.varpi);
            acc += wrap_pi(d - prev);
            prev = d;
            xs.push(f.t_yr);
            ys.push(acc);
        }
        let n = xs.len() as f64;
        let mx = xs.iter().sum::<f64>() / n;
        let my = ys.iter().sum::<f64>() / n;
        let sxy: f64 = xs.iter().zip(&ys).map(|(x, y)| (x - mx) * (y - my)).sum();
        let sxx: f64 = xs.iter().map(|x| (x - mx) * (x - mx)).sum();
        // Not finite if the span is so short that the squares in sxx underflow.
        out.insert(name.clone(), crate::error::number("span_yr", sxy / sxx)?);
    }
    Ok(out)
}

/// \[NEW\] (p2 7.12) Calibrate and feed the result back: the returned system's analytic mean
/// longitudes follow the N-body ones (see [`StarSystem::with_mean_motion_calibration`]).
pub fn calibrate_and_apply(sys: &StarSystem, c: &CalibOpts) -> AstroResult<StarSystem> {
    let scales = calibrate_mean_motions(sys, c)?;
    sys.with_mean_motion_calibration(&scales)
}

/// Initial a-scales so the N-body mean longitudes follow the analytic L0 + n t (mean elements are
/// not osculating). Least-squares slope of the unwrapped difference, scale *= 1 + (2/3) slope / n.
pub fn calibrate_mean_motions(sys: &StarSystem, c: &CalibOpts) -> AstroResult<BTreeMap<String, f64>> {
    let mut scale: BTreeMap<String, f64> = BTreeMap::new();
    for _ in 0..c.iterations {
        let drift = mean_longitude_drift(sys, c, &scale)?;
        for (name, slope) in drift {
            let nn = sys.mean_motion_rad_yr(&name, 0.0)?;
            *scale.entry(name).or_insert(1.0) *= 1.0 + 2.0 / 3.0 * slope / nn;
        }
    }
    Ok(scale)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StabilityReport {
    pub frames: usize,
    /// Frames where some neighbour pair's osculating orbits overlap (q_outer < Q_inner).
    pub crossing_frames: usize,
    pub max_e: Vec<f64>,
    pub energy_error: f64,
}

/// Planet stability over a span (WH map), counting frames with orbit crossing. `span_yr` must be
/// finite and > 0.
pub fn planet_stability(sys: &StarSystem, span_yr: f64, frames: usize) -> AstroResult<StabilityReport> {
    let span_yr = crate::error::positive("span_yr", span_yr)?;
    let times: Vec<f64> = (1..=frames.max(1)).map(|i| span_yr * i as f64 / frames.max(1) as f64).collect();
    let res = integrate_nbody(sys, &times, &NBodyOpts::default())?;
    let mu = MU_SUN * sys.star.mass_msun;
    let mut max_e = vec![0.0_f64; res.names.len()];
    let mut crossing = 0;
    for f in &res.frames {
        let els: Vec<_> = f.states.iter().map(|s| state_to_elements(s, mu)).collect();
        let mut cross = false;
        for (i, el) in els.iter().enumerate() {
            match el {
                Ok(e) => max_e[i] = max_e[i].max(e.e),
                Err(_) => {
                    max_e[i] = 1.0;
                    cross = true;
                }
            }
        }
        for w in els.windows(2) {
            if let (Ok(a), Ok(b)) = (&w[0], &w[1]) {
                if b.a * (1.0 - b.e) < a.a * (1.0 + a.e) {
                    cross = true;
                }
            }
        }
        crossing += cross as usize;
    }
    Ok(StabilityReport { frames: res.frames.len(), crossing_frames: crossing, max_e, energy_error: res.energy_error })
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoonStability {
    Stable,
    /// Two moons came closer than their mutual Hill radius.
    Close,
    /// a <= 0, e >= 1 or |da/a| > 0.2.
    Changed,
}

/// Fate of a planet's moons over `orbits` periods of the innermost moon (planet-centred
/// integration with the star's tide; adaptive integrator). `orbits` must be finite and > 0, also
/// for a planet without moons (which is stable).
pub fn moon_stability(sys: &StarSystem, planet: &str, orbits: f64) -> AstroResult<MoonStability> {
    moon_stability_with(sys, planet, orbits, true)
}

/// [`moon_stability`] with the star's tide on or off. Off reproduces `verify_stability.py`
/// (planet and moons only). With the tide on, an outer moon near the 0.4 R_Hill generator cap has
/// osculating planet-centric elements that swing by ~3 (a/R_H)^3 (about 20 %), so a "changed"
/// fate there may be the osculating swing rather than a lost orbit.
pub fn moon_stability_with(sys: &StarSystem, planet: &str, orbits: f64, with_star: bool) -> AstroResult<MoonStability> {
    let orbits = crate::error::positive("orbits", orbits)?;
    let p = sys.planet(planet)?;
    let moons: Vec<_> = sys.moons.iter().filter(|m| m.parent == planet && m.born_yr.is_none()).collect();
    if moons.is_empty() {
        return Ok(MoonStability::Stable);
    }
    let au3_yr2 = YEAR_S * YEAR_S / (AU_M * AU_M * AU_M);
    let gm_p = G_SI * p.mass_kg * au3_yr2;
    let gm_m: Vec<f64> = moons.iter().map(|m| G_SI * m.mass_kg * au3_yr2).collect();
    let gm_star = if with_star { MU_SUN * sys.star.mass_msun } else { 0.0 };
    let mut states = Vec::new();
    for m in &moons {
        states.push(sys.moon_relative_state(m, 0.0)?);
    }
    let a0: Vec<f64> = moons.iter().map(|m| m.a_km).collect();
    let p_inner = moons.iter().map(|m| sys.moon_period_yr(&m.name)).collect::<AstroResult<Vec<_>>>()?.into_iter().fold(f64::INFINITY, f64::min);
    let a_planet = p.a_au;
    let n_planet = p.n_deg_yr * DEG;
    let f = |t: f64, y: &[f64]| -> Vec<f64> {
        let st = unpack(y);
        // Star position relative to the planet on a circular orbit.
        let star = [-a_planet * math::cos(n_planet * t), -a_planet * math::sin(n_planet * t), 0.0];
        let sn = v3::norm(star);
        let mut out = Vec::with_capacity(y.len());
        for i in 0..st.len() {
            let ri = v3::norm(st[i].r);
            let mut a = v3::scale(st[i].r, -(gm_p + gm_m[i]) / (ri * ri * ri));
            for j in 0..st.len() {
                if i != j {
                    let d = v3::sub(st[j].r, st[i].r);
                    let dn = v3::norm(d);
                    let rj = v3::norm(st[j].r);
                    a = v3::add(a, v3::scale(d, gm_m[j] / (dn * dn * dn)));
                    a = v3::sub(a, v3::scale(st[j].r, gm_m[j] / (rj * rj * rj)));
                }
            }
            let ds = v3::sub(star, st[i].r);
            let dsn = v3::norm(ds);
            a = v3::add(a, v3::scale(ds, gm_star / (dsn * dsn * dsn)));
            a = v3::sub(a, v3::scale(star, gm_star / (sn * sn * sn)));
            out.extend([st[i].v[0], st[i].v[1], st[i].v[2], a[0], a[1], a[2]]);
        }
        out
    };
    let checks = 50usize;
    let mut y = pack(&states);
    let mut t = 0.0;
    let mut h = p_inner / 50.0;
    let total = orbits * p_inner;
    for c in 1..=checks {
        let t1 = total * c as f64 / checks as f64;
        let (ny, nh) = dormand_prince(&f, t, &y, t1, 1e-10, h)?;
        y = ny;
        h = nh;
        t = t1;
        let st = unpack(&y);
        for (i, s) in st.iter().enumerate() {
            match state_to_elements(s, gm_p + gm_m[i]) {
                Ok(el) if el.e < 1.0 && el.a > 0.0 && ((el.a * super::consts::AU_KM - a0[i]) / a0[i]).abs() <= 0.2 => {}
                _ => return Ok(MoonStability::Changed),
            }
        }
        for i in 0..st.len() {
            for j in i + 1..st.len() {
                let d = v3::norm(v3::sub(st[i].r, st[j].r));
                let rh = 0.5 * (v3::norm(st[i].r) + v3::norm(st[j].r)) * math::cbrt((gm_m[i] + gm_m[j]) / (3.0 * gm_p));
                if d < rh {
                    return Ok(MoonStability::Close);
                }
            }
        }
    }
    Ok(MoonStability::Stable)
}

// ---- Validation suite (p2 3.18: verify_stability, compare_rebound; ported as library + tests) ----

/// Census of home two-moon systems over a seed range (`verify_stability moons`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoonCensus {
    pub seeds: u64,
    /// Seeds whose home planet has exactly two moons.
    pub systems: Vec<u64>,
    /// (seed, fate) of every system that was not stable (planet and moons only, as in Python).
    pub unstable: Vec<(u64, MoonStability)>,
    /// \[NEW\] (seed, fate) of systems that are not stable once the star's tide is added.
    pub unstable_with_star: Vec<(u64, MoonStability)>,
}

/// \[NEW\] Port of `verify_stability.check_moons`: every world seed in the range whose home has
/// two moons, integrated for `orbits` periods of the inner moon (adaptive integrator; the Python
/// tool used IAS15). Fates as in [`moon_stability`].
pub fn verify_moons(seeds: core::ops::Range<u64>, orbits: f64) -> AstroResult<MoonCensus> {
    let orbits = crate::error::positive("orbits", orbits)?;
    let mut census = MoonCensus { seeds: seeds.end.saturating_sub(seeds.start), systems: Vec::new(), unstable: Vec::new(), unstable_with_star: Vec::new() };
    for seed in seeds {
        let sys = super::gen::generate_world_system(we_core::id::WorldSeed(seed))?;
        let count = sys.moons.iter().filter(|m| m.parent == sys.home && m.born_yr.is_none()).count();
        if count != 2 {
            continue;
        }
        census.systems.push(seed);
        let fate = moon_stability_with(&sys, &sys.home, orbits, false)?;
        if fate != MoonStability::Stable {
            census.unstable.push((seed, fate));
        }
        let tidal = moon_stability_with(&sys, &sys.home, orbits, true)?;
        if tidal != MoonStability::Stable {
            census.unstable_with_star.push((seed, tidal));
        }
    }
    Ok(census)
}

/// One row of [`verify_planets`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetCheck {
    pub seed: u64,
    /// Largest secular upper bound of e in the system.
    pub secular_e_bound: f64,
    pub report: StabilityReport,
}

/// \[NEW\] Port of `verify_stability.check_planets`: the `top` systems of the seed range with
/// the largest secular e bound, integrated by the Wisdom-Holman map for `span_yr` with
/// `frames` checks of orbit crossing. `span_yr` as in [`planet_stability`].
pub fn verify_planets(seeds: core::ops::Range<u64>, top: usize, span_yr: f64, frames: usize) -> AstroResult<Vec<PlanetCheck>> {
    let span_yr = crate::error::positive("span_yr", span_yr)?;
    let mut rows = Vec::new();
    for seed in seeds {
        let sys = super::gen::generate_world_system(we_core::id::WorldSeed(seed))?;
        let bound = sys.secular.e_bounds().into_iter().fold(0.0, f64::max);
        rows.push((bound, seed, sys));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    rows.into_iter()
        .take(top)
        .map(|(bound, seed, sys)| Ok(PlanetCheck { seed, secular_e_bound: bound, report: planet_stability(&sys, span_yr, frames)? }))
        .collect()
}

/// Peak of a Hann-windowed DFT of a complex series, in "/yr.
///
/// The spectrum |sum_k w_k z_k exp(-i g t_k)| is scanned on a grid over [lo, hi] "/yr with step
/// `grid`, and the best cell is refined by golden-section search.
pub fn windowed_dft_peak(times: &[f64], z: &[crate::util::Complex], lo_arcsec: f64, hi_arcsec: f64, grid_arcsec: f64) -> f64 {
    use crate::util::Complex;
    let n = times.len().min(z.len());
    if n < 2 {
        return 0.0;
    }
    let (t0, t1) = (times[0], times[n - 1]);
    let span = (t1 - t0).max(1e-12);
    let w: Vec<f64> = times[..n].iter().map(|t| 0.5 - 0.5 * math::cos(TWO_PI * (t - t0) / span)).collect();
    let power = |g_arcsec: f64| -> f64 {
        let g = g_arcsec * super::consts::ARCSEC;
        let mut acc = Complex::ZERO;
        for k in 0..n {
            acc += z[k].scale(w[k]) * Complex::cis(-g * (times[k] - t0));
        }
        acc.abs()
    };
    let cells = ((hi_arcsec - lo_arcsec) / grid_arcsec.max(1e-6)).ceil().max(1.0) as usize;
    let (mut best, mut best_p) = (lo_arcsec, -1.0);
    for i in 0..=cells {
        let g = lo_arcsec + (hi_arcsec - lo_arcsec) * i as f64 / cells as f64;
        let p = power(g);
        if p > best_p {
            best = g;
            best_p = p;
        }
    }
    let (x, _) = super::encounter::golden(&mut |g| -power(g), best - grid_arcsec, best + grid_arcsec, 40);
    x
}

/// One planet of [`compare_secular`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecularComparison {
    pub name: String,
    /// Dominant frequency of z = e exp(i varpi), "/yr: N-body and the analytic model.
    pub g_nbody_arcsec: f64,
    pub g_model_arcsec: f64,
    pub e_range_nbody: (f64, f64),
    pub e_range_model: (f64, f64),
}

/// \[NEW\] Port of `compare_rebound`: N-body (Wisdom-Holman) against the analytic secular model
/// over `span_yr` with `frames` samples: e ranges and the dominant secular frequency of each
/// planet's e-vector by a Hann-windowed DFT peak (search band [-60, 60] "/yr). `span_yr` must be
/// finite and > 0.
pub fn compare_secular(sys: &StarSystem, span_yr: f64, frames: usize) -> AstroResult<Vec<SecularComparison>> {
    use crate::util::Complex;
    let span_yr = crate::error::positive("span_yr", span_yr)?;
    let frames = frames.max(16);
    let times: Vec<f64> = (0..frames).map(|i| span_yr * i as f64 / (frames - 1) as f64).collect();
    let res = integrate_nbody(sys, &times, &NBodyOpts::default())?;
    let mut out = Vec::new();
    for (k, name) in res.names.iter().enumerate() {
        let p = sys.planet(name)?;
        let mu = MU_SUN * (sys.star.mass_msun + p.mass_msun);
        let mut z_nb = Vec::with_capacity(frames);
        let mut z_md = Vec::with_capacity(frames);
        for f in &res.frames {
            let el = state_to_elements(&f.states[k], mu)?;
            z_nb.push(Complex::from_polar(el.e, el.varpi));
            let m = sys.planet_elements(name, f.t_yr, Detail::Fine)?;
            z_md.push(Complex::from_polar(m.e, m.varpi));
        }
        let range = |z: &[Complex]| z.iter().fold((f64::INFINITY, 0.0_f64), |(lo, hi), c| (lo.min(c.abs()), hi.max(c.abs())));
        out.push(SecularComparison {
            name: name.clone(),
            g_nbody_arcsec: windowed_dft_peak(&times, &z_nb, -60.0, 60.0, 0.5),
            g_model_arcsec: windowed_dft_peak(&times, &z_md, -60.0, 60.0, 0.5),
            e_range_nbody: range(&z_nb),
            e_range_model: range(&z_md),
        });
    }
    Ok(out)
}

/// Steps between frames one [`NBodyEphemeris`] may have: about 400 MB of states for eight planets.
const EPHEMERIS_MAX_STEPS: f64 = 1e6;
const EPHEMERIS_STEP_LIMIT: AstroError = AstroError::BadParam("step_yr too small: over 1000000 ephemeris steps in the span");

/// Integrated trajectory with cubic Hermite interpolation between frames.
pub struct NBodyEphemeris {
    pub result: NBodyResult,
}

impl NBodyEphemeris {
    /// Trajectory on [t0, t1] with frames at most `step_yr` apart; a single frame if t1 == t0. It
    /// is an error if t1 < t0 or the span needs more than 1,000,000 steps.
    pub fn build(sys: &StarSystem, t0: f64, t1: f64, step_yr: f64) -> AstroResult<NBodyEphemeris> {
        let t0 = crate::error::number("t0", t0)?;
        let t1 = crate::error::in_range("t1", t1, t0, f64::MAX)?;
        let step = crate::error::positive("step_yr", step_yr)?;
        let steps = f64::ceil((t1 - t0) / step);
        if steps > EPHEMERIS_MAX_STEPS {
            return Err(EPHEMERIS_STEP_LIMIT);
        }
        let n = (steps as usize).max(1);
        // The formula rounds: at i = n it can miss t1 by some ulps on either side, so t1 itself is
        // the last time and no earlier one is past it.
        let mut times: Vec<f64> = (0..n).map(|i| (t0 + (t1 - t0) * i as f64 / n as f64).min(t1)).collect();
        times.push(t1);
        // Equal times (t1 == t0, or a step below the resolution of f64 at t0) would leave an
        // interval of length 0 to interpolate in.
        times.dedup();
        let opts = NBodyOpts { t0_yr: t0, ..NBodyOpts::default() };
        Ok(NBodyEphemeris { result: integrate_nbody(sys, &times, &opts)? })
    }
}

impl Ephemeris for NBodyEphemeris {
    fn state(&self, body: &str, t: f64) -> AstroResult<StateVec> {
        let k = self.result.names.iter().position(|n| n == body).ok_or_else(|| AstroError::UnknownBody(body.to_string()))?;
        let t = crate::error::number("t_yr", t)?;
        let fr = &self.result.frames;
        if fr.is_empty() || t < fr[0].t_yr || t > fr[fr.len() - 1].t_yr {
            return Err(AstroError::BadParam("time outside the integrated span"));
        }
        let i = fr.partition_point(|f| f.t_yr <= t).saturating_sub(1).min(fr.len().saturating_sub(2));
        if fr.len() == 1 {
            return Ok(fr[0].states[k]);
        }
        let (a, b) = (&fr[i], &fr[i + 1]);
        let h = b.t_yr - a.t_yr;
        let s = (t - a.t_yr) / h;
        let (h00, h10, h01, h11) = (2.0 * s * s * s - 3.0 * s * s + 1.0, s * s * s - 2.0 * s * s + s, -2.0 * s * s * s + 3.0 * s * s, s * s * s - s * s);
        let (d00, d10, d01, d11) = (6.0 * s * s - 6.0 * s, 3.0 * s * s - 4.0 * s + 1.0, -6.0 * s * s + 6.0 * s, 3.0 * s * s - 2.0 * s);
        let (sa, sb) = (a.states[k], b.states[k]);
        let mut r = [0.0; 3];
        let mut v = [0.0; 3];
        for c in 0..3 {
            r[c] = h00 * sa.r[c] + h10 * h * sa.v[c] + h01 * sb.r[c] + h11 * h * sb.v[c];
            v[c] = (d00 * sa.r[c] + d10 * h * sa.v[c] + d01 * sb.r[c] + d11 * h * sb.v[c]) / h;
        }
        Ok(StateVec { r, v })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orbits::system::solar_system;

    #[test]
    fn kepler_drift_closes_an_orbit() {
        let (r, v) = kepler_drift([1.0, 0.0, 0.0], [0.0, TWO_PI * 1.1, 0.0], MU_SUN, 0.0);
        assert!((r[0] - 1.0).abs() < 1e-12 && (v[1] - TWO_PI * 1.1).abs() < 1e-12);
        let mu = MU_SUN;
        let el = super::super::kepler::Elements { a: 1.3, e: 0.4, inc: 0.2, node: 0.3, argp: 0.5, mean_anomaly: 0.1, varpi: 0.8 };
        let s = super::super::kepler::orbit_state(&el, mu);
        let p = super::super::kepler::period_years(1.3, mu);
        let (r, _) = kepler_drift(s.r, s.v, mu, p);
        assert!(v3::norm(v3::sub(r, s.r)) < 1e-9);
    }

    #[test]
    fn solar_system_is_stable_and_conserves_energy() {
        let sys = solar_system();
        let wh = integrate_nbody(&sys, &[100.0, 1000.0], &NBodyOpts::default()).unwrap();
        assert!(wh.energy_error < 1e-6, "{}", wh.energy_error);
        let dp = integrate_nbody(&sys, &[50.0], &NBodyOpts { integrator: Integrator::DormandPrince, ..NBodyOpts::default() }).unwrap();
        assert!(dp.energy_error < 1e-8, "{}", dp.energy_error);
        // Earth stays near 1 AU.
        let k = wh.names.iter().position(|n| n == "Earth").unwrap();
        let r = v3::norm(wh.frames[1].states[k].r);
        assert!(r > 0.97 && r < 1.03);
        let rep = planet_stability(&sys, 2000.0, 20).unwrap();
        assert_eq!(rep.crossing_frames, 0);
        assert_eq!(moon_stability(&sys, "Earth", 30.0).unwrap(), MoonStability::Stable);
    }

    #[test]
    fn invalid_tolerance_and_times_are_errors() {
        let sys = solar_system();
        for integrator in [Integrator::DormandPrince, Integrator::WisdomHolman] {
            for tolerance in [0.0, -1e-10, f64::NAN, f64::INFINITY] {
                match integrate_nbody(&sys, &[50.0], &NBodyOpts { integrator, tolerance, ..NBodyOpts::default() }) {
                    Err(AstroError::Invalid(e)) => assert_eq!(e.field, "tolerance"),
                    other => panic!("{integrator:?}, tolerance {tolerance}: {other:?}"),
                }
            }
        }
        let f = |_: f64, y: &[f64]| vec![y[0]];
        for tol in [0.0, -1e-10, f64::NAN] {
            assert!(dormand_prince(&f, 0.0, &[1.0], 1.0, tol, 0.1).is_err(), "{tol}");
        }
        // A NaN t0 or t1 used to return the start state as the state at t1.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for (field, t0, t1, h0) in [("t0", bad, 1.0, 0.1), ("t1", 0.0, bad, 0.1), ("h0", 0.0, 1.0, bad)] {
                match dormand_prince(&f, t0, &[1.0], t1, 1e-10, h0) {
                    Err(AstroError::Invalid(e)) => assert_eq!(e.field, field, "{bad}"),
                    other => panic!("{field} = {bad}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn invalid_a_scale_is_an_error() {
        let sys = solar_system();
        for integrator in [Integrator::DormandPrince, Integrator::WisdomHolman] {
            // With an explicit step too: the default one also fails on a broken orbit.
            for dt_yr in [None, Some(0.01)] {
                let run = |name: &str, scale: f64| {
                    let a_scale = BTreeMap::from([(name.to_string(), scale)]);
                    integrate_nbody(&sys, &[0.01], &NBodyOpts { integrator, dt_yr, a_scale, ..NBodyOpts::default() })
                };
                // f64::MAX is a valid number, but Neptune's scaled axis overflows.
                for (name, scale) in [("Earth", -1.0), ("Earth", 0.0), ("Earth", f64::NAN), ("Earth", f64::INFINITY), ("Neptune", f64::MAX)] {
                    match run(name, scale) {
                        Err(AstroError::Invalid(e)) => assert_eq!(e.field, "a_scale"),
                        other => panic!("{integrator:?}, {dt_yr:?}, {name} x {scale}: {other:?}"),
                    }
                }
                // Wrong case, and a moon: neither is a planet of the system.
                for name in ["earth", "Moon"] {
                    assert_eq!(run(name, 1.01), Err(AstroError::UnknownBody(name.to_string())), "{integrator:?}, {dt_yr:?}");
                }
                assert!(run("Earth", 1.01).is_ok(), "{integrator:?}, {dt_yr:?}");
            }
        }
    }

    #[test]
    fn non_finite_states_are_errors() {
        // |r|^2 overflows at 1e200 AU: the start is finite, the first Kepler drift is not.
        let far = |dt_yr| NBodyOpts { dt_yr, a_scale: BTreeMap::from([("Earth".to_string(), 1e200)]), ..NBodyOpts::default() };
        let sys = solar_system();
        assert_eq!(integrate_nbody(&sys, &[0.01], &far(Some(0.01))), Err(AstroError::BadParam("the N-body state is not finite")));
        // |r|^2 underflows at 1e-200 AU: the energy is infinite from the start. At t = 0 no step is
        // taken; at t = 0.01 Dormand-Prince would fail with a step underflow if the start passed.
        for integrator in [Integrator::DormandPrince, Integrator::WisdomHolman] {
            for t in [0.0, 0.01] {
                let near = NBodyOpts { integrator, dt_yr: Some(0.01), a_scale: BTreeMap::from([("Earth".to_string(), 1e-200)]), ..NBodyOpts::default() };
                assert_eq!(integrate_nbody(&sys, &[t], &near), Err(AstroError::BadParam("the N-body state is not finite")), "{integrator:?}, {t}");
            }
        }
        // The default step used to skip a planet without an elliptic orbit.
        assert_eq!(integrate_nbody(&sys, &[0.01], &far(None)), Err(AstroError::NotElliptic));
        // Two planets at one point: finite coordinates, infinite energy.
        let s = StateVec { r: [1.0, 0.0, 0.0], v: [0.0, TWO_PI, 0.0] };
        assert!(to_dh(MU_SUN, &[1e-4], &[s]).finite_energy().is_ok());
        assert!(to_dh(MU_SUN, &[1e-4, 1e-4], &[s, s]).finite_energy().is_err());
    }

    #[test]
    fn a_step_below_the_resolution_of_time_is_an_error() {
        // t + dt == t at 1e6 yr: the fixed-step loop used to run forever.
        let sys = solar_system();
        let run = |t0_yr: f64, dt: f64, t1: f64| integrate_nbody(&sys, &[t1], &NBodyOpts { t0_yr, dt_yr: Some(dt), ..NBodyOpts::default() });
        for (t0, t1) in [(1e6, 1e6 + 1.0), (-1e6, -1e6 + 1.0), (0.0, 1e6)] {
            match run(t0, 1e-11, t1) {
                Err(AstroError::Invalid(e)) => assert_eq!(e.field, "dt_yr"),
                other => panic!("{t0}..{t1}: {other:?}"),
            }
        }
        assert!(run(1e6, 0.01, 1e6 + 1.0).is_ok());
        // The default step underflows to 0, and with every time 0 the resolution bound is 0 too: the
        // loop used to run forever.
        let tiny = NBodyOpts { a_scale: BTreeMap::from([("Mercury".to_string(), 1e-110)]), ..NBodyOpts::default() };
        match integrate_nbody(&sys, &[0.0], &tiny) {
            Err(AstroError::Invalid(e)) => assert_eq!(e.field, "dt_yr"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn moon_stability_needs_a_positive_span() {
        // Zero and NaN spans used to report the moons as stable with nothing integrated.
        let sys = solar_system();
        for orbits in [0.0, -30.0, f64::NAN, f64::INFINITY] {
            // Venus has no moons.
            for planet in ["Earth", "Venus"] {
                match moon_stability(&sys, planet, orbits) {
                    Err(AstroError::Invalid(e)) => assert_eq!(e.field, "orbits"),
                    other => panic!("{planet}, {orbits}: {other:?}"),
                }
            }
            assert!(verify_moons(0..0, orbits).is_err(), "{orbits}");
        }
        assert_eq!(moon_stability(&sys, "Venus", 30.0), Ok(MoonStability::Stable));
    }

    #[test]
    fn planet_checks_need_a_positive_span() {
        // A zero span used to pass: a stable report, a zero drift and a unit a-scale with nothing
        // integrated.
        fn rejected<T: core::fmt::Debug>(what: &str, span_yr: f64, res: AstroResult<T>) {
            match res {
                Err(AstroError::Invalid(e)) => assert_eq!(e.field, "span_yr", "{what}, {span_yr}"),
                other => panic!("{what}, {span_yr}: {other:?}"),
            }
        }
        let sys = solar_system();
        for span_yr in [0.0, -100.0, f64::NAN, f64::INFINITY] {
            let c = CalibOpts { iterations: 1, span_yr, frames: 2 };
            rejected("planet_stability", span_yr, planet_stability(&sys, span_yr, 2));
            rejected("verify_planets", span_yr, verify_planets(0..0, 1, span_yr, 2));
            rejected("compare_secular", span_yr, compare_secular(&sys, span_yr, 16));
            rejected("mean_longitude_drift", span_yr, mean_longitude_drift(&sys, &c, &BTreeMap::new()));
            rejected("calibrate_mean_motions", span_yr, calibrate_mean_motions(&sys, &c));
            rejected("calibrate_and_apply", span_yr, calibrate_and_apply(&sys, &c));
        }
        // Positive, but its square underflows to 0: the fit has no slope.
        let tiny = CalibOpts { iterations: 1, span_yr: 1e-170, frames: 2 };
        rejected("mean_longitude_drift", tiny.span_yr, mean_longitude_drift(&sys, &tiny, &BTreeMap::new()));
    }

    #[test]
    fn dormand_prince_reaches_the_end_time_or_fails() {
        let grow = |_: f64, y: &[f64]| vec![y[0]];
        let (y, _) = dormand_prince(&grow, 0.0, &[1.0], 1.0, 1e-10, 1e-3).unwrap();
        assert!((y[0] - math::exp(1.0)).abs() < 1e-8, "{}", y[0]);
        // The step limit runs out before t1.
        assert_eq!(dormand_prince_limited(&grow, 0.0, &[1.0], 1.0, 1e-10, 1e-3, 3), Err(DP_STEP_LIMIT));
        // y = 1 / (1 - t) has no value at t = 2: the step underflows, long before the step limit.
        assert_eq!(dormand_prince(&|_, y| vec![y[0] * y[0]], 0.0, &[1.0], 2.0, 1e-10, 1e-3), Err(DP_UNDERFLOW));
        // No derivative after t = 0.5.
        assert_eq!(dormand_prince(&|t, _| vec![if t > 0.5 { f64::NAN } else { 1.0 }], 0.0, &[0.0], 1.0, 1e-10, 0.1), Err(DP_UNDERFLOW));
        // A first step below the resolution of t still advances.
        let (y, _) = dormand_prince(&|_, _| vec![1.0], 1e9, &[0.0], 1e9 + 1.0, 1e-10, 1e-12).unwrap();
        assert!((y[0] - 1.0).abs() < 1e-5, "{}", y[0]);
    }

    #[test]
    fn dormand_prince_retries_a_non_finite_trial_step() {
        // The first trial steps overshoot to y < 0, where the derivative is NaN.
        let f = |_: f64, y: &[f64]| vec![if y[0] < 0.0 { f64::NAN } else { -50.0 * y[0] }];
        let (y, _) = dormand_prince(&f, 0.0, &[1.0], 0.2, 1e-10, 1.0).unwrap();
        assert!((y[0] - math::exp(-10.0)).abs() < 1e-8, "{}", y[0]);
    }

    #[test]
    fn windowed_dft_finds_the_dominant_mode() {
        use crate::util::Complex;
        let a = super::super::consts::ARCSEC;
        let times: Vec<f64> = (0..2000).map(|i| 200_000.0 * i as f64 / 1999.0).collect();
        let z: Vec<Complex> = times.iter().map(|&t| Complex::from_polar(0.044, 4.3 * a * t + 0.3) + Complex::from_polar(0.016, 28.2 * a * t + 1.0)).collect();
        let g = windowed_dft_peak(&times, &z, -60.0, 60.0, 0.5);
        assert!((g - 4.3).abs() < 0.3, "{g}");
        let z2: Vec<Complex> = times.iter().map(|&t| Complex::from_polar(0.015, 4.3 * a * t) + Complex::from_polar(0.048, 28.2 * a * t)).collect();
        assert!((windowed_dft_peak(&times, &z2, -60.0, 60.0, 0.5) - 28.2).abs() < 0.5);
    }

    #[test]
    fn giants_g5_g6_nbody_against_secular() {
        let sys = solar_system().subsystem(&["Jupiter", "Saturn", "Uranus", "Neptune"]).unwrap();
        let rows = compare_secular(&sys, 200_000.0, 2000).unwrap();
        let get = |n: &str| rows.iter().find(|r| r.name == n).unwrap().clone();
        let (j, s) = (get("Jupiter"), get("Saturn"));
        eprintln!("{rows:#?}");
        // La2004: g5 = 4.257 "/yr, g6 = 28.245 "/yr (dominant in Jupiter and Saturn respectively).
        assert!((j.g_nbody_arcsec - 4.26).abs() < 1.0, "g5 N-body {}", j.g_nbody_arcsec);
        assert!((s.g_nbody_arcsec - 28.2).abs() < 3.0, "g6 N-body {}", s.g_nbody_arcsec);
        // Raw Laplace-Lagrange underestimates g6 (near 5:2 resonance) but is within 25 %.
        assert!((s.g_model_arcsec / s.g_nbody_arcsec - 1.0).abs() < 0.25, "{} vs {}", s.g_model_arcsec, s.g_nbody_arcsec);
        assert!((j.g_model_arcsec - j.g_nbody_arcsec).abs() < 1.5);
        // e ranges overlap and Jupiter's e stays in its known band.
        for r in [&j, &s] {
            assert!(r.e_range_nbody.0 < r.e_range_model.1 && r.e_range_model.0 < r.e_range_nbody.1, "{r:?}");
        }
        assert!(j.e_range_nbody.0 > 0.02 && j.e_range_nbody.1 < 0.07, "{:?}", j.e_range_nbody);
    }

    #[test]
    fn verify_moons_over_200_seeds() {
        let census = verify_moons(0..200, 300.0).unwrap();
        eprintln!("two-moon systems {} unstable {:?}", census.systems.len(), census.unstable);
        assert!(!census.systems.is_empty());
        assert!(census.unstable.is_empty(), "{:?}", census.unstable);
        // With the star's tide only the outermost-cap moons may leave the osculating band.
        for (seed, _) in &census.unstable_with_star {
            let sys = crate::orbits::gen::generate_world_system(we_core::id::WorldSeed(*seed)).unwrap();
            let p = sys.planet(&sys.home).unwrap();
            let hill = p.a_au * super::super::consts::AU_KM * math::cbrt(p.mass_kg / (3.0 * sys.star.mass_msun * super::super::consts::MSUN_KG));
            let outer = sys.moons.iter().filter(|m| m.parent == sys.home).map(|m| m.a_km / hill).fold(0.0, f64::max);
            assert!(outer > 0.35, "seed {seed}: outer moon at {outer} R_H");
        }
        assert!(census.unstable_with_star.len() * 4 <= census.systems.len(), "{:?}", census.unstable_with_star);
    }

    #[test]
    fn verify_planets_top_secular_bounds() {
        let rows = verify_planets(0..200, 2, 3000.0, 30).unwrap();
        eprintln!("{rows:?}");
        assert_eq!(rows.len(), 2);
        assert!(rows[0].secular_e_bound >= rows[1].secular_e_bound);
        for r in &rows {
            assert_eq!(r.report.crossing_frames, 0, "{r:?}");
            assert!(r.report.energy_error < 1e-4, "{r:?}");
        }
    }

    /// Full-scale port of `verify_stability planets` (top 4 of 200 seeds, 200 kyr, 40 frames).
    /// Tens of millions of Wisdom-Holman steps; not part of the default run, but of `scripts/check.sh`.
    #[test]
    #[ignore = "slow (over a minute); run with: cargo test --release -p we-astro --features nbody verify_planets_full_spec -- --ignored"]
    fn verify_planets_full_spec() {
        for r in verify_planets(0..200, 4, 200_000.0, 40).unwrap() {
            assert_eq!(r.report.crossing_frames, 0, "{r:?}");
        }
    }

    #[test]
    fn calibration_is_fed_back_into_the_model() {
        let sys = crate::orbits::gen::generate_world_system(we_core::id::WorldSeed(5)).unwrap();
        let c = CalibOpts { iterations: 2, span_yr: 400.0, frames: 20 };
        let before = mean_longitude_drift(&sys, &c, &BTreeMap::new()).unwrap();
        let mut flat = sys.clone();
        for x in flat.secular.dn_rad_yr.iter_mut() {
            *x = 0.0;
        }
        let without = mean_longitude_drift(&flat, &c, &BTreeMap::new()).unwrap();
        let cal = calibrate_and_apply(&sys, &c).unwrap();
        let after = mean_longitude_drift(&cal, &c, &BTreeMap::new()).unwrap();
        eprintln!("without dn {without:?}\nwith dn {before:?}\ncalibrated {after:?}");
        // The analytic secular d(epsilon)/dt (p2 7.12) already removes part of the drift in total.
        let sum = |m: &BTreeMap<String, f64>| m.values().map(|x| x.abs()).sum::<f64>();
        assert!(sum(&before) < sum(&without), "{} vs {}", sum(&before), sum(&without));
        let worst = before.values().fold(0.0_f64, |m, x| m.max(x.abs()));
        let worst_after = after.values().fold(0.0_f64, |m, x| m.max(x.abs()));
        assert!(worst_after < 0.3 * worst.max(1e-9), "{worst} -> {worst_after}");
        assert_eq!(calibrate_and_apply(&sys, &c).unwrap(), cal, "deterministic");
    }

    #[test]
    fn ephemeris_interpolates() {
        let sys = solar_system();
        let eph = NBodyEphemeris::build(&sys, 0.0, 2.0, 0.01).unwrap();
        let s = eph.state("Earth", 1.005).unwrap();
        let a = sys.state("Earth", 1.005).unwrap();
        assert!(v3::norm(v3::sub(s.r, a.r)) < 2e-3, "{:?} {:?}", s.r, a.r);
        assert!(eph.state("Earth", 3.0).is_err());
        // A NaN time is not outside the span by comparison; it used to give a NaN state.
        assert!(matches!(eph.state("Earth", f64::NAN), Err(AstroError::Invalid(e)) if e.field == "t_yr"));
    }

    #[test]
    fn ephemeris_checks_its_span() {
        let sys = solar_system();
        for (field, t0, t1, step) in [
            ("t0", f64::NAN, 1.0, 0.01),
            ("t0", f64::NEG_INFINITY, 1.0, 0.01),
            ("t1", 0.0, f64::NAN, 0.01),
            // Used to panic with a capacity overflow.
            ("t1", 0.0, f64::INFINITY, 0.01),
            ("t1", 0.0, -1.0, 0.01),
            ("step_yr", 0.0, 1.0, 0.0),
        ] {
            match NBodyEphemeris::build(&sys, t0, t1, step).map(|e| e.result) {
                Err(AstroError::Invalid(e)) => assert_eq!(e.field, field, "{t0}..{t1} by {step}"),
                other => panic!("{t0}..{t1} by {step}: {other:?}"),
            }
        }
        // Too many frames, also when their number or the span overflows.
        for (t0, t1, step) in [(0.0, 2.0, 1e-300), (0.0, 2.0, f64::MIN_POSITIVE), (-f64::MAX, f64::MAX, 0.01)] {
            assert_eq!(NBodyEphemeris::build(&sys, t0, t1, step).map(|e| e.result), Err(EPHEMERIS_STEP_LIMIT), "{t0}..{t1} by {step}");
        }
        // An empty span is one frame, and steps below the resolution of t give no equal frames:
        // both used to interpolate over an interval of length 0 and return NaN. On [0, 0.208] the
        // last frame used to be an ulp before t1, so that the state at t1 was an error.
        for (t0, t1, step) in [(0.0, 0.0, 0.01), (1e6, 1e6 + 1e-9, 1e-11), (0.0, 0.208, 0.01)] {
            let eph = NBodyEphemeris::build(&sys, t0, t1, step).unwrap();
            assert_eq!(eph.result.frames.last().map(|f| f.t_yr), Some(t1), "{t0}..{t1}");
            assert!(eph.result.frames.windows(2).all(|w| w[0].t_yr < w[1].t_yr), "{t0}..{t1}");
            let (s, a) = (eph.state("Earth", t1).unwrap(), sys.state("Earth", t1).unwrap());
            assert!(s.r.iter().chain(&s.v).all(|x| x.is_finite()), "{s:?}");
            assert!(v3::norm(v3::sub(s.r, a.r)) < 2e-3, "{:?} {:?}", s.r, a.r);
        }
        assert_eq!(NBodyEphemeris::build(&sys, 0.0, 0.0, 0.01).unwrap().result.frames.len(), 1);
    }
}
