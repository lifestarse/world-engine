//! Two-body motion (p2 3.2-3.4): Kepler's equation, the orbit frame, elements <-> state.

use crate::error::{AstroError, AstroResult};
use crate::util::{v3, wrap_2pi, wrap_pi};
use serde::{Deserialize, Serialize};
use we_core::math;

/// Mean orbital elements, angles in radians; ellipse only (0 <= e < 1).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Elements {
    /// Semi-major axis, AU.
    pub a: f64,
    pub e: f64,
    pub inc: f64,
    pub node: f64,
    pub argp: f64,
    pub mean_anomaly: f64,
    /// node + argp.
    pub varpi: f64,
}

/// Shape-only elements used by MOID (no phase).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrbitShape {
    pub a: f64,
    pub e: f64,
    pub inc: f64,
    pub node: f64,
    pub argp: f64,
}

impl Elements {
    pub fn shape(&self) -> OrbitShape {
        OrbitShape { a: self.a, e: self.e, inc: self.inc, node: self.node, argp: self.argp }
    }
}

/// Position (AU) and velocity (AU/yr).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateVec {
    pub r: [f64; 3],
    pub v: [f64; 3],
}

/// Eccentric anomaly for 0 <= e < 1: Newton with a safeguarding bracket, tol 1e-13.
pub fn solve_kepler(m: f64, e: f64) -> AstroResult<f64> {
    solve_kepler_tol(m, e, 1e-13)
}

/// [`solve_kepler`] with an explicit tolerance (the encounter search uses 1e-9).
pub fn solve_kepler_tol(mean: f64, e: f64, tol: f64) -> AstroResult<f64> {
    if !(0.0..1.0).contains(&e) {
        return Err(AstroError::BadParam("need an ellipse: 0 <= e < 1"));
    }
    if !mean.is_finite() {
        return Err(AstroError::Invalid(we_core::error::InvalidInput::new("mean_anomaly", we_core::error::InvalidReason::NonFinite)));
    }
    Ok(kepler_raw(mean, e, tol))
}

pub(crate) fn kepler_raw(mean: f64, e: f64, tol: f64) -> f64 {
    let m = wrap_pi(mean);
    if e == 0.0 || m == 0.0 {
        return m;
    }
    let sign = if m > 0.0 { 1.0 } else { -1.0 };
    let m = m.abs();
    let (mut lo, mut hi) = (0.0_f64, math::PI);
    let sm = math::sin(m);
    let mut x = m + e * sm / (1.0 - math::sin(m + e) + sm).max(1e-12);
    x = x.clamp(lo, hi);
    for _ in 0..80 {
        let f = x - e * math::sin(x) - m;
        if f > 0.0 {
            hi = x;
        } else {
            lo = x;
        }
        let d = 1.0 - e * math::cos(x);
        let mut nx = if d > 0.0 { x - f / d } else { 0.5 * (lo + hi) };
        if !(lo..=hi).contains(&nx) {
            nx = 0.5 * (lo + hi);
        }
        if (nx - x).abs() <= tol * (1.0 + x.abs()) {
            x = nx;
            break;
        }
        x = nx;
    }
    sign * x
}

/// Unit vectors P (to pericentre) and Q of the orbit plane.
pub fn orbit_frame(inc: f64, node: f64, argp: f64) -> ([f64; 3], [f64; 3]) {
    let (ci, si) = (math::cos(inc), math::sin(inc));
    let (cn, sn) = (math::cos(node), math::sin(node));
    let (cw, sw) = (math::cos(argp), math::sin(argp));
    let p = [cn * cw - sn * sw * ci, sn * cw + cn * sw * ci, sw * si];
    let q = [-cn * sw - sn * cw * ci, -sn * sw + cn * cw * ci, cw * si];
    (p, q)
}

/// Position on the ellipse, AU.
pub fn orbit_position(el: &Elements) -> [f64; 3] {
    position_raw(el.a, el.e, el.inc, el.node, el.argp, el.mean_anomaly, 1e-13)
}

pub(crate) fn position_raw(a: f64, e: f64, inc: f64, node: f64, argp: f64, mean: f64, tol: f64) -> [f64; 3] {
    let big_e = kepler_raw(mean, e.clamp(0.0, 0.999_999_999), tol);
    let x = a * (math::cos(big_e) - e);
    let y = a * math::sqrt(1.0 - e * e) * math::sin(big_e);
    let (p, q) = orbit_frame(inc, node, argp);
    [p[0] * x + q[0] * y, p[1] * x + q[1] * y, p[2] * x + q[2] * y]
}

/// Position and velocity for gravitational parameter mu (AU^3/yr^2).
pub fn orbit_state(el: &Elements, mu: f64) -> StateVec {
    state_raw(el.a, el.e, el.inc, el.node, el.argp, el.mean_anomaly, mu)
}

pub(crate) fn state_raw(a: f64, e: f64, inc: f64, node: f64, argp: f64, mean: f64, mu: f64) -> StateVec {
    let e = e.clamp(0.0, 0.999_999_999);
    let big_e = kepler_raw(mean, e, 1e-13);
    let (ce, se) = (math::cos(big_e), math::sin(big_e));
    let b = math::sqrt(1.0 - e * e);
    let (x, y) = (a * (ce - e), a * b * se);
    let rate = math::sqrt(mu / a) / (a * (1.0 - e * ce));
    let (vx, vy) = (-a * se * rate, a * b * ce * rate);
    let (p, q) = orbit_frame(inc, node, argp);
    StateVec {
        r: [p[0] * x + q[0] * y, p[1] * x + q[1] * y, p[2] * x + q[2] * y],
        v: [p[0] * vx + q[0] * vy, p[1] * vx + q[1] * vy, p[2] * vx + q[2] * vy],
    }
}

/// Osculating elements of an elliptic state (p2 3.4).
pub fn state_to_elements(s: &StateVec, mu: f64) -> AstroResult<Elements> {
    let r = s.r;
    let v = s.v;
    let rn = v3::norm(r);
    let v2 = v3::dot(v, v);
    let energy = 0.5 * v2 - mu / rn;
    if !(energy < 0.0) {
        return Err(AstroError::NotElliptic);
    }
    let a = -mu / (2.0 * energy);
    let h = v3::cross(r, v);
    let hn = v3::norm(h);
    let inc = math::acos((h[2] / hn).clamp(-1.0, 1.0));
    let (nx, ny) = (-h[1], h[0]);
    let nn = math::hypot(nx, ny);
    let node = if nn > 1e-14 { wrap_2pi(math::atan2(ny, nx)) } else { 0.0 };
    let rv = v3::dot(r, v);
    let k = v2 - mu / rn;
    let ev = [(k * r[0] - rv * v[0]) / mu, (k * r[1] - rv * v[1]) / mu, (k * r[2] - rv * v[2]) / mu];
    let e = v3::norm(ev);
    let u = [math::cos(node), math::sin(node), 0.0];
    let w = v3::scale(v3::cross(h, u), 1.0 / hn);
    let (argp, mean) = if e > 1e-12 {
        let argp = wrap_2pi(math::atan2(v3::dot(ev, w), v3::dot(ev, u)));
        let p = v3::scale(ev, 1.0 / e);
        let q = v3::scale(v3::cross(h, p), 1.0 / hn);
        let cos_e = v3::dot(r, p) / a + e;
        let sin_e = v3::dot(r, q) / (a * math::sqrt(1.0 - e * e));
        let big_e = math::atan2(sin_e, cos_e);
        (argp, wrap_2pi(big_e - e * math::sin(big_e)))
    } else {
        (0.0, wrap_2pi(math::atan2(v3::dot(r, w), v3::dot(r, u))))
    };
    Ok(Elements { a, e, inc, node, argp, mean_anomaly: mean, varpi: wrap_2pi(node + argp) })
}

/// Orbital period 2 pi sqrt(a^3 / mu), yr.
pub fn period_years(a: f64, mu: f64) -> f64 {
    math::TAU * math::sqrt(a * a * a / mu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orbits::consts::MU_SUN;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    #[test]
    fn kepler_residuals() {
        let s = Stream::root(WorldSeed(11)).sub("kepler");
        let mut es: Vec<f64> = (0..2998).map(|i| 0.99 * s.unit_at(2 * i)).collect();
        es.push(0.999);
        es.push(0.99999);
        for (i, &e) in es.iter().enumerate() {
            let m = -20.0 + 40.0 * s.unit_at(2 * i as u64 + 1);
            let big_e = solve_kepler(m, e).unwrap();
            let resid = wrap_pi(big_e - e * math::sin(big_e) - m);
            assert!(resid.abs() < 1e-10, "e {e} m {m}: {resid}");
        }
        assert!(solve_kepler(1.0, 1.0).is_err());
        assert!(solve_kepler(1.0, -0.1).is_err());
    }

    #[test]
    fn state_round_trip() {
        let s = Stream::root(WorldSeed(12)).sub("rt");
        for i in 0..400u64 {
            let el = Elements {
                a: 0.2 + 39.8 * s.unit_at(6 * i),
                e: 0.001 + 0.949 * s.unit_at(6 * i + 1),
                inc: 0.01 + 3.09 * s.unit_at(6 * i + 2),
                node: math::TAU * s.unit_at(6 * i + 3),
                argp: math::TAU * s.unit_at(6 * i + 4),
                mean_anomaly: math::TAU * s.unit_at(6 * i + 5),
                varpi: 0.0,
            };
            let st = orbit_state(&el, MU_SUN);
            let back = state_to_elements(&st, MU_SUN).unwrap();
            assert!((back.a - el.a).abs() < 1e-8 * el.a.max(1.0), "{i}");
            assert!((back.e - el.e).abs() < 1e-8);
            assert!((back.inc - el.inc).abs() < 1e-8);
            let p2 = orbit_position(&back);
            assert!(v3::norm(v3::sub(p2, st.r)) < 1e-7 * el.a.max(1.0));
        }
        let hyper = StateVec { r: [1.0, 0.0, 0.0], v: [0.0, 20.0, 0.0] };
        assert_eq!(state_to_elements(&hyper, MU_SUN), Err(AstroError::NotElliptic));
    }
}
