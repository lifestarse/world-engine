//! \[NEW\] Native N-body integration (feature "nbody", p2 3.18 and 8): a Wisdom-Holman map in
//! democratic heliocentric coordinates (WHFast-equivalent kick-drift-kick, Kepler drift by
//! universal variables) and an adaptive Dormand-Prince 5(4) integrator for close or exact work.
//! Uses: the check of the secular theory and an N-body ephemeris.

use super::consts::{MU_SUN, TWO_PI};
use super::kepler::{state_to_elements, StateVec};
use super::observe::Ephemeris;
use super::system::{Detail, StarSystem};
use crate::error::{AstroError, AstroResult};
use crate::util::v3;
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

// ---- Validation suite (p2 3.18: verify_stability, compare_rebound; ported as library + tests) ----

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
mod tests;
