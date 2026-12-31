//! Tides at a coast point (p3 3.9): equilibrium degree-2 potential per body split into long-period,
//! diurnal and semidiurnal species, ocean basin resonance, shelf step, a 1-D frictional bay, depth caps
//! with a soft limiter, high/low water, spring/neap, ranges and tidal power.
//!
//! [NEW] (p3 8): storm-surge hook, tidal current at a bay mouth or open coast, rate from the
//! unclamped curve (fixes "slack while saturated", p3 7.7).

use crate::astro::{self, remainder};
use crate::consts::*;
use crate::error::{fin, invalid, within, SkyError, SkyResult};
use crate::sky::{local_theta, moon_vector, sun_vector, suns, to_equator, MoonPhaseName};
use crate::system::{tidal_torque, MoonPlane, PlanetSystem};
use serde::{Deserialize, Serialize};
use we_core::math::{self, PI, TAU};
use we_core::rng::Domain;

/// RNG domain of the seeded along-coast phase.
pub const TIDES_DOMAIN: Domain = Domain("sky.tides");

/// A tiny complex number (no external crate).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct C64 {
    pub re: f64,
    pub im: f64,
}

impl C64 {
    pub const ONE: C64 = C64 { re: 1.0, im: 0.0 };
    pub const ZERO: C64 = C64 { re: 0.0, im: 0.0 };
    pub fn new(re: f64, im: f64) -> C64 {
        C64 { re, im }
    }
    pub fn abs(self) -> f64 {
        math::hypot(self.re, self.im)
    }
    pub fn arg(self) -> f64 {
        math::atan2(self.im, self.re)
    }
    pub fn inv(self) -> C64 {
        let d = self.re * self.re + self.im * self.im;
        C64 { re: self.re / d, im: -self.im / d }
    }
    pub fn scale(self, k: f64) -> C64 {
        C64 { re: self.re * k, im: self.im * k }
    }
}

impl core::ops::Add for C64 {
    type Output = C64;
    fn add(self, o: C64) -> C64 {
        C64 { re: self.re + o.re, im: self.im + o.im }
    }
}
impl core::ops::Mul for C64 {
    type Output = C64;
    fn mul(self, o: C64) -> C64 {
        C64 { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
}

/// Body raising a tide.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyRef {
    Star,
    /// \[NEW\] The second of two near stars that the planet circles together.
    SecondStar,
    Moon(usize),
}

/// One bay (all dimensions > 0).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bay {
    pub length_km: f64,
    pub mouth_width_km: f64,
    pub head_width_km: f64,
    pub mouth_depth_m: f64,
    pub head_depth_m: f64,
}

/// A coast point. Defaults: ocean depth of the planet, basin 5000 km, shelf 50 m, not open ocean.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CoastPoint {
    pub lat: f64,
    pub lon: f64,
    pub ocean_depth_m: Option<f64>,
    pub basin_width_km: Option<f64>,
    pub shelf_depth_m: Option<f64>,
    pub open_ocean: bool,
    pub bay: Option<Bay>,
}

/// The normalized coast point.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CoastSite {
    pub lat: f64,
    pub lon: f64,
    pub ocean_depth_m: f64,
    pub basin_width_km: f64,
    pub shelf_depth_m: f64,
    pub open_ocean: bool,
    pub bay: Option<Bay>,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forcer {
    pub body: BodyRef,
    /// Body mass / planet mass.
    pub q: f64,
    pub a_m: f64,
    /// Tidal (synodic) frequency, rad/s.
    pub omega: f64,
    pub orbit_n: f64,
    pub ecc: f64,
    pub locked: bool,
    pub mean_sin2_dec: f64,
    pub max_dec: f64,
    pub tilt: f64,
    pub falls_at_s: Option<f64>,
    pub h_mean_m: f64,
    pub gain_long: f64,
    pub gain_1: f64,
    pub lag_1: f64,
    pub gain_2: f64,
    pub lag_2: f64,
    pub mean_m: f64,
}

/// Precomputed response of one coast point (cache it per coast cell).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CoastResponse {
    pub point: CoastSite,
    pub forcers: Vec<Forcer>,
    pub cap_m: f64,
    pub mouth_amp_m: f64,
    pub swing_bound_m: f64,
    pub swing_gain: f64,
    pub lat_rad: f64,
    pub lon_rad: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TideTrend {
    Rising,
    Falling,
    Slack,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TideState {
    pub height_m: f64,
    pub mean_level_m: f64,
    pub unlimited_height_m: f64,
    pub unlimited_swing_m: f64,
    /// From the gain-scaled unclamped curve (p3 7.7 fixed).
    pub rate_m_per_h: f64,
    pub state: TideTrend,
    pub limited: bool,
    pub swing_gain: f64,
    pub cap_m: f64,
    pub by_body: Vec<(BodyRef, f64)>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterKind {
    High,
    Low,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TideExtremum {
    pub t_s: f64,
    pub kind: WaterKind,
    pub height_m: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyzygyKind {
    Spring,
    Neap,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpringNeapEvent {
    pub t_s: f64,
    pub kind: SyzygyKind,
    pub moon_phase: MoonPhaseName,
    pub moon_index: usize,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Constituent {
    pub body: BodyRef,
    pub equilibrium_height_m: f64,
    pub semidiurnal_amp_m: f64,
    pub period_h: Option<f64>,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CoarseTide {
    pub spring_range_m: f64,
    pub neap_range_m: f64,
    pub mean_range_m: f64,
    pub cap_range_m: f64,
}

// ------------------------------------------------------------------------------------------ low level

/// Equilibrium amplitude q (R/d)^3 R (rigid sphere, sub-body point). Earth: Moon 0.357 m, Sun 0.164 m.
pub fn equilibrium_height_m(q: f64, r: f64, d: f64) -> f64 {
    q * math::powi(r / d, 3) * r
}

/// Soft limiter: monotone, |out| < cap (knee at 0.7 cap).
pub fn soft_limit(z: f64, cap: f64) -> f64 {
    if cap <= 0.0 {
        return 0.0;
    }
    let knee = KNEE * cap;
    if z.abs() <= knee {
        return z;
    }
    let rest = (1.0 - KNEE) * cap;
    z.signum() * (knee + rest * math::tanh((z.abs() - knee) / rest))
}

/// Basin resonator 1 / (1 - s^2 + i s/Q), omega0 = pi sqrt(g h)/L; omega <= 0 gives 1.
pub fn basin_response(omega: f64, length_m: f64, depth_m: f64, g: f64) -> C64 {
    if omega <= 0.0 {
        return C64::ONE;
    }
    let w0 = PI * math::sqrt(g * depth_m) / length_m;
    let s = omega / w0;
    C64::new(1.0 - s * s, s / BASIN_Q).inv()
}

/// Shelf step transmission 2/(1 + sqrt(min(1, h_shelf/h_ocean))).
pub fn shelf_transmission(h_ocean: f64, h_shelf: f64) -> f64 {
    2.0 / (1.0 + math::sqrt((h_shelf / h_ocean).min(1.0)))
}

fn bay_shape(bay: &Bay, x: f64) -> (f64, f64) {
    let length = bay.length_km * 1000.0;
    let f = x / length;
    let b0 = bay.mouth_width_km * 1000.0;
    let b1 = bay.head_width_km * 1000.0;
    (b0 + (b1 - b0) * f, bay.mouth_depth_m + (bay.head_depth_m - bay.mouth_depth_m) * f)
}

fn check_bay(bay: &Bay) -> SkyResult<()> {
    for (v, f) in [
        (bay.length_km, "bay.length_km"),
        (bay.mouth_width_km, "bay.mouth_width_km"),
        (bay.head_width_km, "bay.head_width_km"),
        (bay.mouth_depth_m, "bay.mouth_depth_m"),
        (bay.head_depth_m, "bay.head_depth_m"),
    ] {
        if !fin(v, f)?.is_sign_positive() || v <= 0.0 {
            return Err(invalid(f, "must be positive"));
        }
    }
    Ok(())
}

/// Head/mouth complex ratio of a 1-D channel with linear width and depth, quadratic friction linearized
/// after Lorentz, RK4 with 48 steps and 10 friction iterations (p3 3.9).
pub fn bay_response(omega: f64, bay: &Bay, g: f64, mouth_amp_m: f64) -> SkyResult<C64> {
    check_bay(bay)?;
    Ok(bay_solve(omega, bay, g, mouth_amp_m).0)
}

/// Bay solution: (head/mouth ratio, mouth flux per unit head amplitude, scale head per mouth).
fn bay_solve(omega: f64, bay: &Bay, g: f64, mouth_amp_m: f64) -> (C64, C64, f64) {
    if omega <= 0.0 {
        return (C64::ONE, C64::ZERO, 1.0);
    }
    let n = BAY_STEPS;
    let length = bay.length_km * 1000.0;
    let dx = -length / n as f64;
    let mut fric = vec![1e-6; n + 1];
    let rhs = |x: f64, z: C64, q: C64, r: f64| -> (C64, C64) {
        let (b, h) = bay_shape(bay, x);
        let dz = C64::new(r, omega) * q;
        let dz = dz.scale(-1.0 / (g * b * h));
        let dq = C64::new(0.0, -omega * b) * z;
        (dz, dq)
    };
    let mut z0 = C64::ONE;
    let mut q0 = C64::ZERO;
    for _ in 0..10 {
        let mut z = C64::ONE;
        let mut q = C64::ZERO;
        let mut states = Vec::with_capacity(n + 1);
        states.push((z, q));
        for i in 0..n {
            let x = length * (n - i) as f64 / n as f64;
            let r = 0.5 * (fric[n - i] + fric[n - i - 1]);
            let k1 = rhs(x, z, q, r);
            let k2 = rhs(x + dx / 2.0, z + k1.0.scale(dx / 2.0), q + k1.1.scale(dx / 2.0), r);
            let k3 = rhs(x + dx / 2.0, z + k2.0.scale(dx / 2.0), q + k2.1.scale(dx / 2.0), r);
            let k4 = rhs(x + dx, z + k3.0.scale(dx), q + k3.1.scale(dx), r);
            z = z + (k1.0 + k2.0.scale(2.0) + k3.0.scale(2.0) + k4.0).scale(dx / 6.0);
            q = q + (k1.1 + k2.1.scale(2.0) + k3.1.scale(2.0) + k4.1).scale(dx / 6.0);
            states.push((z, q));
        }
        z0 = z;
        q0 = q;
        let scale = mouth_amp_m / z0.abs().max(1e-9);
        for (i, (_z, qq)) in states.iter().enumerate() {
            let idx = n - i;
            let (b, h) = bay_shape(bay, length * idx as f64 / n as f64);
            let speed = qq.abs() * scale / (b * h);
            let new = 8.0 / (3.0 * PI) * DRAG_CD * speed / h;
            fric[idx] = 0.5 * fric[idx] + 0.5 * new.max(1e-6);
        }
    }
    (z0.inv(), q0, 1.0 / z0.abs().max(1e-9))
}

fn fold(angle: f64) -> f64 {
    let a = remainder(angle, TAU).abs();
    a.min(PI - a)
}

fn body_tilt(sys: &PlanetSystem, moon: Option<&crate::system::Moon>) -> (f64, f64, f64) {
    let eps = sys.planet.obliquity_rad;
    let (cos2, top) = match moon {
        None => (math::cos(eps) * math::cos(eps), fold(eps)),
        Some(m) if m.plane == MoonPlane::Equator => {
            let i = m.inclination_rad;
            (math::cos(i) * math::cos(i), fold(i))
        }
        Some(m) => {
            let i = m.inclination_rad;
            let c = math::cos(i) * math::cos(eps);
            let s = math::sin(i) * math::sin(eps);
            let cos2 = c * c + 0.5 * s * s;
            let low = (eps - i).abs();
            let high = (eps + i).min(TAU - (eps + i));
            let top = if low <= PI / 2.0 && PI / 2.0 <= high { PI / 2.0 } else { fold(low).max(fold(high)) };
            (cos2, top)
        }
    };
    let cos2 = cos2.clamp(0.0, 1.0);
    (0.5 * (1.0 - cos2), top, math::acos(math::sqrt(cos2)))
}

/// Tide-raising bodies of a system: the star, the second of two near ones, then the moons in system order. A second star that
/// stands outside is too far to raise a tide.
pub fn forcers(sys: &PlanetSystem) -> Vec<Forcer> {
    let r = sys.planet.radius_m;
    let sp = &sys.spin;
    let blank = |body, q: f64, a: f64, omega, orbit_n, ecc, locked, tilt: (f64, f64, f64), falls| Forcer {
        body,
        q,
        a_m: a,
        omega,
        orbit_n,
        ecc,
        locked,
        mean_sin2_dec: tilt.0,
        max_dec: tilt.1,
        tilt: tilt.2,
        falls_at_s: falls,
        h_mean_m: equilibrium_height_m(q, r, a),
        gain_long: 0.0,
        gain_1: 0.0,
        lag_1: 0.0,
        gain_2: 0.0,
        lag_2: 0.0,
        mean_m: 0.0,
    };
    let star = |body, mass_kg: f64| {
        blank(
            body,
            mass_kg / sys.planet.mass_kg,
            sys.orbit.a_m,
            (sp.omega - sp.sgn * sys.orbit.n).abs(),
            sys.orbit.n,
            sys.orbit.e,
            sp.star_locked && sp.resonance == Some(1.0),
            body_tilt(sys, None),
            None,
        )
    };
    // Two near stars weigh together what the planet circles.
    let second_kg = sys.companion.as_ref().filter(|c| c.near).map(|c| c.mass_kg);
    let mut out = vec![star(BodyRef::Star, sys.star.mass_kg - second_kg.unwrap_or(0.0))];
    out.extend(second_kg.map(|kg| star(BodyRef::SecondStar, kg)));
    for m in &sys.moons {
        out.push(blank(
            BodyRef::Moon(m.index),
            m.mass_ratio,
            m.a_m,
            (sp.omega - m.spin_sgn * m.n).abs(),
            m.n_abs,
            m.eccentricity,
            sp.moon_locked_index == Some(m.index),
            body_tilt(sys, Some(m)),
            m.falls_at_s,
        ));
    }
    out
}

fn site_phase(sys: &PlanetSystem, lat: f64, lon: f64) -> f64 {
    let s = sys.seed.domain(TIDES_DOMAIN);
    let p: [f64; 3] = [0u64, 1, 2].map(|i| TAU * s.unit(("tide_phase", i)));
    math::cos(lat) * math::sin(lon + p[0])
        + 0.5 * math::cos(lat) * math::cos(lat) * math::sin(2.0 * lon + p[1])
        + 0.5 * math::sin(lat + p[2])
}

fn normal_point(sys: &PlanetSystem, p: &CoastPoint) -> SkyResult<CoastSite> {
    let lat = within(p.lat, -90.0, 90.0, "coast.lat")?;
    let lon = within(p.lon, -360.0, 360.0, "coast.lon")?;
    let pos = |v: Option<f64>, d: f64, f: &'static str| -> SkyResult<f64> {
        let x = fin(v.unwrap_or(d), f)?;
        if x <= 0.0 {
            return Err(invalid(f, "must be positive"));
        }
        Ok(x)
    };
    let site = CoastSite {
        lat,
        lon,
        ocean_depth_m: pos(p.ocean_depth_m, sys.planet.ocean_depth_m, "coast.ocean_depth_m")?,
        basin_width_km: pos(p.basin_width_km, 5000.0, "coast.basin_width_km")?,
        shelf_depth_m: pos(p.shelf_depth_m, 50.0, "coast.shelf_depth_m")?,
        open_ocean: p.open_ocean,
        bay: p.bay,
    };
    if let Some(b) = &site.bay {
        check_bay(b)?;
    }
    Ok(site)
}

fn swing_bound(f: &Forcer, long_f: f64, diurnal_f: f64, semi_f: f64) -> f64 {
    let e = f.ecc;
    let h_near = f.h_mean_m / math::powi(1.0 - e, 3);
    let two_dec = if f.max_dec >= PI / 4.0 { 1.0 } else { math::sin(2.0 * f.max_dec) };
    if f.locked {
        let peak = f.gain_long * long_f.abs() + f.gain_1 * diurnal_f.abs() * two_dec + f.gain_2 * semi_f;
        return (h_near - f.h_mean_m) * peak + h_near * peak * (4.0 * e).min(2.0);
    }
    let mt = 3.0 * f.mean_sin2_dec - 1.0;
    let sm = math::sin(f.max_dec);
    let long_swing = (3.0 * sm * sm - 1.0 - mt).max(mt + 1.0);
    let h_orb = f.h_mean_m * math::powf(1.0 - e * e, -1.5);
    let long = f.gain_long * long_f.abs() * (h_near * long_swing + (h_near - h_orb) * mt.abs());
    long + h_near * (f.gain_1 * diurnal_f.abs() * two_dec + f.gain_2 * semi_f)
}

/// Precompute the response of a coast point (p3 3.9 coast_response).
pub fn coast_response(sys: &PlanetSystem, point: &CoastPoint) -> SkyResult<CoastResponse> {
    let p = normal_point(sys, point)?;
    let g = sys.planet.gravity;
    let lat = math::to_rad(p.lat);
    let lon = math::to_rad(p.lon);
    let site = site_phase(sys, lat, lon);
    let mut fs = forcers(sys);
    let shelf = if p.open_ocean { 1.0 } else { shelf_transmission(p.ocean_depth_m, p.shelf_depth_m) };
    let gamma = sys.planet.love_gamma;
    let outer = |w: f64| basin_response(w, p.basin_width_km * 1000.0, p.ocean_depth_m, g).scale(gamma * shelf);
    let cl = math::cos(lat);
    let wf = |f: &Forcer| if f.locked { f.omega.max(f.orbit_n) } else { f.omega };
    let mut mouth = 0.0;
    for f in &fs {
        let h = f.h_mean_m * if f.locked { (3.0 * f.ecc).min(1.0) } else { 1.0 };
        mouth += 0.75 * h * cl * cl * outer(2.0 * wf(f)).abs();
    }
    let mouth = mouth.max(1e-3);
    for f in fs.iter_mut() {
        let w = wf(f);
        let mut g1 = outer(w);
        let mut g2 = outer(2.0 * w);
        if let (Some(bay), false) = (&p.bay, p.open_ocean) {
            g1 = g1 * bay_solve(w, bay, g, mouth).0;
            g2 = g2 * bay_solve(2.0 * w, bay, g, mouth).0;
        }
        f.gain_long = gamma;
        f.gain_1 = g1.abs();
        f.lag_1 = -g1.arg() + site;
        f.gain_2 = g2.abs();
        f.lag_2 = -g2.arg() + 2.0 * site;
    }
    let cap = if p.open_ocean {
        OPEN_DEPTH_CAP * p.ocean_depth_m
    } else {
        let mut depth = p.ocean_depth_m.min(p.shelf_depth_m);
        if let Some(b) = &p.bay {
            depth = depth.min(b.head_depth_m);
        }
        COAST_DEPTH_CAP * depth
    };
    let (sl, cl) = (math::sin(lat), math::cos(lat));
    let (long_f, diurnal_f, semi_f) = (0.25 * (3.0 * sl * sl - 1.0), 1.5 * sl * cl, 0.75 * cl * cl);
    let mut bound = 0.0;
    for f in fs.iter_mut() {
        f.mean_m = if f.locked {
            0.0
        } else {
            f.h_mean_m * math::powf(1.0 - f.ecc * f.ecc, -1.5) * f.gain_long * long_f * (3.0 * f.mean_sin2_dec - 1.0)
        };
        bound += swing_bound(f, long_f, diurnal_f, semi_f);
    }
    let gain = if bound > 0.0 { soft_limit(bound, cap) / bound } else { 1.0 };
    Ok(CoastResponse { point: p, forcers: fs, cap_m: cap, mouth_amp_m: mouth, swing_bound_m: bound, swing_gain: gain, lat_rad: lat, lon_rad: lon })
}

fn geometry(sys: &PlanetSystem, f: &Forcer, t: f64) -> (f64, f64, f64) {
    let v = match f.body {
        BodyRef::Star => suns(sys, t).0.at,
        BodyRef::SecondStar => match suns(sys, t).1 {
            Some(s) => s.at,
            None => return (f64::INFINITY, 0.0, 0.0),
        },
        BodyRef::Moon(i) => match sys.moon(i) {
            Ok(m) => moon_vector(sys, m, t),
            Err(_) => return (f64::INFINITY, 0.0, 0.0),
        },
    };
    let q = to_equator(sys, v.xyz());
    (v.r, astro::clamp1(q[2] / v.r), math::atan2(q[1], q[0]))
}

fn static_part(sys: &PlanetSystem, c: &CoastResponse, f: &Forcer) -> f64 {
    let lat = c.lat_rad;
    let cl = math::cos(lat);
    let mut hour = sys.spin.theta0 + c.lon_rad;
    if let BodyRef::Moon(i) = f.body {
        if let Ok(m) = sys.moon(i) {
            hour -= m.node0 + m.argp + m.m0;
        }
    }
    let sl = math::sin(lat);
    f.h_mean_m * (0.25 * (3.0 * sl * sl - 1.0) * -f.gain_long + 0.75 * cl * cl * f.gain_2 * math::cos(2.0 * hour - f.lag_2))
}

/// Raw total, summed mean and per-body contributions at t.
fn evaluate(sys: &PlanetSystem, c: &CoastResponse, t: f64) -> (f64, f64, Vec<(BodyRef, f64)>) {
    let mut parts = Vec::with_capacity(c.forcers.len());
    let (total, mean) = evaluate_with(sys, c, t, |f| geometry(sys, f, t), |b, z| parts.push((b, z)));
    (total, mean, parts)
}

/// The tide sum with the body geometry supplied by `geo` (so a batch can share it across coasts) and
/// each body's contribution reported to `part`. Same arithmetic, in the same order, for every caller.
fn evaluate_with(
    sys: &PlanetSystem,
    c: &CoastResponse,
    t: f64,
    mut geo: impl FnMut(&Forcer) -> (f64, f64, f64),
    mut part: impl FnMut(BodyRef, f64),
) -> (f64, f64) {
    let (sl, cl) = (math::sin(c.lat_rad), math::cos(c.lat_rad));
    let long_f = 0.25 * (3.0 * sl * sl - 1.0);
    let d_f = 0.75 * 2.0 * sl * cl;
    let s_f = 0.75 * cl * cl;
    let rp = sys.planet.radius_m;
    let mut total = 0.0;
    let mut mean = 0.0;
    let theta = local_theta(sys, c.lon_rad, t);
    for f in &c.forcers {
        if f.falls_at_s.is_some_and(|x| t > x) {
            part(f.body, 0.0);
            continue;
        }
        let (r, sd, ra) = geo(f);
        let cd = math::sqrt((1.0 - sd * sd).max(0.0));
        let hour = theta - ra;
        let h = equilibrium_height_m(f.q, rp, r);
        let mut z = h
            * (f.gain_long * long_f * (3.0 * sd * sd - 1.0)
                + f.gain_1 * d_f * 2.0 * sd * cd * math::cos(hour - f.lag_1)
                + f.gain_2 * s_f * cd * cd * math::cos(2.0 * hour - f.lag_2));
        if f.locked {
            z -= static_part(sys, c, f);
        }
        total += z;
        mean += f.mean_m;
        part(f.body, z);
    }
    (total, mean)
}

/// [NEW] (p3 8 "batch tides over many coast cells"): heights of many coasts at one time.
///
/// The body positions (the costly Kepler solves) are computed once per body for the whole batch,
/// and each coast then needs only its own trigonometry. The result equals `height_m` for each coast
/// exactly (same arithmetic in the same order). Plain loops over a structure of shared geometry, no
/// `unsafe` and no platform SIMD intrinsics; the compiler may vectorise the per-coast loop.
pub fn heights_batch(sys: &PlanetSystem, coasts: &[CoastResponse], t: f64) -> SkyResult<Vec<f64>> {
    let t = fin(t, "t")?;
    // Shared geometry, keyed by body; BodyRef is Ord so lookups are deterministic.
    let mut geo: std::collections::BTreeMap<BodyRef, (f64, f64, f64)> = std::collections::BTreeMap::new();
    let mut out = Vec::with_capacity(coasts.len());
    for c in coasts {
        let (total, mean) = evaluate_with(
            sys,
            c,
            t,
            |f| *geo.entry(f.body).or_insert_with(|| geometry(sys, f, t)),
            |_, _| {},
        );
        out.push(((total - mean) * c.swing_gain).clamp(-c.cap_m, c.cap_m));
    }
    Ok(out)
}

/// [NEW] (p3 8): convenience for one coast at many times (a tide-table column); equals `height_m`
/// at each time exactly. Rejects a non-finite time before computing anything.
pub fn heights_series(sys: &PlanetSystem, c: &CoastResponse, times: &[f64]) -> SkyResult<Vec<f64>> {
    for &t in times {
        fin(t, "t")?;
    }
    Ok(times.iter().map(|&t| height_m(sys, c, t)).collect())
}

/// Deviation of the water level from the local mean, m; |result| <= cap.
pub fn height_m(sys: &PlanetSystem, c: &CoastResponse, t: f64) -> f64 {
    let (total, mean, _) = evaluate(sys, c, t);
    ((total - mean) * c.swing_gain).clamp(-c.cap_m, c.cap_m)
}

/// [NEW] (p3 8 storm-surge hook): wind and pressure set-up added before the cap.
pub fn height_with_surge(sys: &PlanetSystem, c: &CoastResponse, t: f64, surge_m: f64) -> SkyResult<f64> {
    let s = fin(surge_m, "surge_m")?;
    let (total, mean, _) = evaluate(sys, c, t);
    Ok(((total - mean) * c.swing_gain + s).clamp(-c.cap_m, c.cap_m))
}

/// Density of sea water of 3.5 % salt, kg/m^3 (a property of the material).
pub const SEA_WATER_DENSITY: f64 = 1025.0;

/// Inverse barometer set-up, m: the water column that weighs as much as the missing air,
/// dp / (rho_w g). About 1 cm per hPa at 9.8 m/s^2.
pub fn inverse_barometer_m(pressure_hpa: f64, mean_hpa: f64, gravity_ms2: f64) -> f64 {
    (mean_hpa - pressure_hpa) * 100.0 / (SEA_WATER_DENSITY * gravity_ms2)
}

/// Wind stress drag coefficient over water (typical 1.2e-3..2.5e-3). [unverified]
pub const WIND_STRESS_CD: f64 = 1.5e-3;

/// Steady wind set-up over a fetch: eta = rho_a Cd U^2 F / (rho_w g h) (onshore wind > 0), with
/// the gravity and the air density (p / (R T), kg/m^3) of the planet. [NEW]
pub fn wind_setup_m(onshore_wind_ms: f64, fetch_km: f64, depth_m: f64, gravity_ms2: f64, air_density: f64) -> f64 {
    let u = onshore_wind_ms;
    air_density * WIND_STRESS_CD * u * u.abs() * fetch_km * 1000.0 / (SEA_WATER_DENSITY * gravity_ms2 * depth_m.max(1.0))
}

/// The tide at a coast point (p3 3.9 tide_at).
pub fn tide_at(sys: &PlanetSystem, c: &CoastResponse, t: f64) -> TideState {
    let (raw, mean, parts) = evaluate(sys, c, t);
    let z = ((raw - mean) * c.swing_gain).clamp(-c.cap_m, c.cap_m);
    let unclamped = |x: f64| {
        let (r, m, _) = evaluate(sys, c, x);
        (r - m) * c.swing_gain
    };
    let rate = (unclamped(t + 60.0) - unclamped(t - 60.0)) / 120.0 * 3600.0;
    TideState {
        height_m: z,
        mean_level_m: soft_limit(mean, MEAN_CAP_SHARE * c.cap_m),
        unlimited_height_m: raw,
        unlimited_swing_m: raw - mean,
        rate_m_per_h: rate,
        state: if rate > 0.0 {
            TideTrend::Rising
        } else if rate < 0.0 {
            TideTrend::Falling
        } else {
            TideTrend::Slack
        },
        limited: c.swing_gain < 1.0,
        swing_gain: c.swing_gain,
        cap_m: c.cap_m,
        by_body: parts,
    }
}

/// [NEW] (p3 8 tidal currents): mean current at the bay mouth from the tidal prism (bay area times the
/// rate of rise, over the mouth section), or the long-wave current eta sqrt(g/h) on an open coast. m/s,
/// positive = flood (water moving inshore).
pub fn tidal_current_ms(sys: &PlanetSystem, c: &CoastResponse, t: f64) -> f64 {
    let st = tide_at(sys, c, t);
    let rate_ms = st.rate_m_per_h / 3600.0;
    match (&c.point.bay, c.point.open_ocean) {
        (Some(b), false) => {
            let area = b.length_km * 1000.0 * 0.5 * (b.mouth_width_km + b.head_width_km) * 1000.0;
            rate_ms * area / (b.mouth_width_km * 1000.0 * b.mouth_depth_m)
        }
        _ => {
            let h = if c.point.open_ocean { c.point.ocean_depth_m } else { c.point.shelf_depth_m.min(c.point.ocean_depth_m) };
            let w = c.forcers.iter().filter(|f| !f.locked && f.omega > 0.0).map(|f| 2.0 * f.omega).fold(0.0, f64::max);
            if w <= 0.0 {
                return 0.0;
            }
            // Amplitude of the velocity equals sqrt(g/h) eta; the sign follows the rate.
            rate_ms / w * math::sqrt(sys.planet.gravity / h)
        }
    }
}

fn check_interval(t0: f64, t1: f64) -> SkyResult<()> {
    fin(t0, "t0")?;
    fin(t1, "t1")?;
    if t1 <= t0 {
        return Err(invalid("t1", "must be after t0"));
    }
    Ok(())
}

/// High and low waters in the half-open window [t0, t1) (p3 3.9; a window of more than
/// MAX_TOTAL_SCAN_STEPS steps, or too far from the epoch to tell its steps apart, is refused).
pub fn tide_extrema(sys: &PlanetSystem, c: &CoastResponse, t0: f64, t1: f64) -> SkyResult<Vec<TideExtremum>> {
    check_interval(t0, t1)?;
    let fastest = c
        .forcers
        .iter()
        .filter(|f| f.omega > 0.0 && !f.locked)
        .map(|f| TAU / (2.0 * f.omega))
        .fold(None, |acc: Option<f64>, p| Some(acc.map_or(p, |a| a.min(p))));
    let period = fastest.unwrap_or(sys.orbit.period_s / 2.0);
    let step = period / 16.0;
    // The scan grid is a global lattice k step padded by one step on each side of [t0, t1), and only
    // extrema with t0 <= t < t1 are kept: an extremum near either end is still bracketed, and two
    // adjacent windows share grid points and brackets, so splitting a window gives exactly the
    // concatenation of the parts (events.rs).
    let ts: Vec<f64> = lattice_indices(t0, t1, step, 1.0, MAX_TOTAL_SCAN_STEPS)?.map(|k| k as f64 * step).collect();
    let zs: Vec<f64> = ts.iter().map(|&x| height_m(sys, c, x)).collect();
    let mut out = Vec::new();
    for i in 1..ts.len() - 1 {
        let high = zs[i] >= zs[i - 1] && zs[i] > zs[i + 1];
        let low = zs[i] <= zs[i - 1] && zs[i] < zs[i + 1];
        if !(high || low) {
            continue;
        }
        let sign = if high { 1.0 } else { -1.0 };
        // [NEW] (p3 8): Brent's method (parabolic steps with golden-section fallback) to 0.5 s.
        let r = crate::optim::brent_max(|x| sign * height_m(sys, c, x), ts[i - 1], ts[i + 1], 0.25, 60);
        let tm = r.x;
        if !(t0 <= tm && tm < t1) {
            continue;
        }
        out.push(TideExtremum { t_s: tm, kind: if high { WaterKind::High } else { WaterKind::Low }, height_m: sign * r.fx });
    }
    Ok(out)
}

/// Largest index magnitude of a lattice scan: 2^53, up to which every integer is exact in f64.
const MAX_LATTICE_INDEX: f64 = 9_007_199_254_740_992.0;

/// Indices k of the lattice `k step` that cover the angles or times [lo, hi], widened by `pad` on each side.
/// Both checks are made in f64, before the cast to i64 (which saturates, so padding after it would
/// overflow). More than `max_steps` steps are refused as `ScanTooLong`; a short window so far from the
/// epoch that neighbouring indices are no longer distinct in f64 is refused as an invalid time.
pub(crate) fn lattice_indices(lo: f64, hi: f64, step: f64, pad: f64, max_steps: u64) -> SkyResult<core::ops::RangeInclusive<i64>> {
    let k0 = (lo / step).floor() - pad;
    let k1 = (hi / step).ceil() + pad;
    let count = k1 - k0;
    if !count.is_finite() || count > max_steps as f64 {
        return Err(SkyError::ScanTooLong { steps: if count.is_finite() { count as u64 } else { u64::MAX } });
    }
    if k0.abs().max(k1.abs()) > MAX_LATTICE_INDEX {
        return Err(invalid("t1", "window too far from the epoch to resolve the steps of the scan"));
    }
    Ok(k0 as i64..=k1 as i64)
}

/// Syzygies (spring) and quadratures (neap) of one moon while it exists (p3 3.9; a window of more than
/// MAX_TOTAL_SCAN_STEPS quarter lunations is refused).
pub fn spring_neap(sys: &PlanetSystem, moon_index: usize, t0: f64, t1: f64) -> SkyResult<Vec<SpringNeapEvent>> {
    check_interval(t0, t1)?;
    let moon = sys.moon(moon_index)?;
    let rate = moon.n_ecl - sys.orbit.n;
    if rate == 0.0 {
        return Ok(Vec::new());
    }
    let elong = |t: f64| moon_vector(sys, moon, t).lon - sun_vector(sys, t).lon;
    let base = elong(0.0);
    let lo = (t0 * rate + base).min(t1 * rate + base);
    let hi = (t0 * rate + base).max(t1 * rate + base);
    let ks = lattice_indices(lo, hi, PI / 2.0, 2.0, MAX_TOTAL_SCAN_STEPS)?;
    let (first, last) = if rate > 0.0 {
        (MoonPhaseName::FirstQuarter, MoonPhaseName::LastQuarter)
    } else {
        (MoonPhaseName::LastQuarter, MoonPhaseName::FirstQuarter)
    };
    let kinds = [
        (SyzygyKind::Spring, MoonPhaseName::New),
        (SyzygyKind::Neap, first),
        (SyzygyKind::Spring, MoonPhaseName::Full),
        (SyzygyKind::Neap, last),
    ];
    let mut out = Vec::new();
    for k in ks {
        let target = k as f64 * PI / 2.0;
        let mut t = (target - base) / rate;
        for _ in 0..8 {
            t -= remainder(elong(t) - target, TAU) / rate;
        }
        if t0 <= t && t <= t1 && !sys.moon_fallen(moon, t) {
            let (kind, phase) = kinds[k.rem_euclid(4) as usize];
            out.push(SpringNeapEvent { t_s: t, kind, moon_phase: phase, moon_index });
        }
    }
    out.sort_by(|a, b| a.t_s.total_cmp(&b.t_s));
    Ok(out)
}

/// Equilibrium semidiurnal constituents (no ocean response).
pub fn tide_constituents(sys: &PlanetSystem, lat_deg: f64) -> Vec<Constituent> {
    let cl = math::cos(math::to_rad(lat_deg));
    forcers(sys)
        .iter()
        .map(|f| {
            let decl = math::powi(math::cos(f.tilt / 2.0), 4);
            let amp = if f.locked { 0.0 } else { 0.75 * f.h_mean_m * cl * cl * decl * (1.0 - 2.5 * f.ecc * f.ecc) };
            Constituent {
                body: f.body,
                equilibrium_height_m: f.h_mean_m,
                semidiurnal_amp_m: amp,
                period_h: if f.omega > 0.0 { Some(TAU / (2.0 * f.omega) / 3600.0) } else { None },
            }
        })
        .collect()
}

/// Cheap ranges without time (p3 3.9 coarse_tide).
pub fn coarse_tide(c: &CoastResponse) -> CoarseTide {
    let lat = c.lat_rad;
    let cl = math::cos(lat);
    let mut peaks = Vec::new();
    let mut typical = Vec::new();
    for f in &c.forcers {
        let h = f.h_mean_m * if f.locked { (3.0 * f.ecc).min(1.0) } else { 1.0 };
        let st = math::sin(f.tilt);
        let s2 = st * st;
        let rms_semi = math::sqrt((1.0 - s2 + 0.375 * s2 * s2).max(0.0));
        let a1 = 0.75 * h * math::sin(2.0 * lat).abs() * math::sin(2.0 * f.tilt).abs() / math::sqrt(2.0) * f.gain_1;
        let a2 = 0.75 * h * cl * cl * f.gain_2;
        // Two near stars stand on one side and pull together.
        if let (BodyRef::SecondStar, Some(p), Some(q)) = (f.body, peaks.last_mut(), typical.last_mut()) {
            *p += a1 + a2;
            *q += a1 + a2 * rms_semi;
            continue;
        }
        peaks.push(a1 + a2);
        typical.push(a1 + a2 * rms_semi);
    }
    let mut order: Vec<usize> = (0..peaks.len()).collect();
    order.sort_by(|&i, &j| peaks[j].total_cmp(&peaks[i]).then(i.cmp(&j)));
    let top = order.first().map_or(0.0, |&i| peaks[i]);
    let rest: f64 = order.iter().skip(1).map(|&i| peaks[i]).sum();
    let cap = c.cap_m;
    let gain = c.swing_gain;
    CoarseTide {
        spring_range_m: 2.0 * cap.min(gain * (top + rest)),
        neap_range_m: 2.0 * cap.min(gain * (top - rest).max(0.0)),
        mean_range_m: 2.0 * cap.min(gain * math::sqrt(typical.iter().map(|a| a * a).sum())),
        cap_range_m: 2.0 * cap,
    }
}

/// Tidal dissipation in the planet's spin at the present k2/Q, W (Earth about 3.6 TW).
pub fn tidal_power_w(sys: &PlanetSystem) -> f64 {
    forcers(sys)
        .iter()
        .filter(|f| !f.locked)
        .map(|f| tidal_torque(sys.planet.k2_over_q, f.q * sys.planet.mass_kg, sys.planet.radius_m, f.a_m) * f.omega)
        .sum()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::system::{build_system, earth_spec};
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    fn earth() -> PlanetSystem {
        build_system(&earth_spec(), Stream::root(WorldSeed(1))).unwrap()
    }

    #[test]
    fn two_near_stars_pull_each_from_its_place_and_both_are_eclipsed() {
        let seed = || Stream::root(WorldSeed(3));
        let one = build_system(&earth_spec(), seed()).unwrap();
        let mut spec = earth_spec();
        spec.companion = Some(crate::system::CompanionSpec {
            mass_sun: 0.4,
            luminosity_sun: 0.3,
            radius_sun: 0.8,
            separation_au: 0.2,
            eccentricity: 0.1,
            near: true,
            tilt_deg: Some(1.0),
        });
        let two = build_system(&spec, seed()).unwrap();
        let (a, b) = (forcers(&one), forcers(&two));
        assert_eq!((b[0].body, b[1].body), (BodyRef::Star, BodyRef::SecondStar));
        assert!((b[0].q + b[1].q - a[0].q).abs() < 1e-9 * a[0].q, "both weigh what the planet circles");
        let coast = |s: &PlanetSystem| coast_response(s, &CoastPoint { lat: 20.0, open_ocean: true, ..Default::default() }).unwrap();
        let (x, y) = (coarse_tide(&coast(&one)), coarse_tide(&coast(&two)));
        assert!((x.neap_range_m - y.neap_range_m).abs() < 1e-6);
        let ev = crate::sky::eclipses_between(&two, 0.0, 10.0 * two.orbit.period_s).unwrap();
        let of = |second: bool| ev.iter().filter(|e| e.second == second).count();
        assert!(of(false) > 20 && of(true) > 20, "{} and {}", of(false), of(true));
    }

    #[test]
    fn a_runaway_spring_neap_window_is_refused_not_overflowed() {
        let sys = earth();
        // The lattice index is past i64 at the end, at the start, and at both ends.
        for (t0, t1) in [(0.0, 1e300), (-1e300, 0.0), (-1e300, 1e300)] {
            assert_eq!(spring_neap(&sys, 0, t0, t1), Err(SkyError::ScanTooLong { steps: u64::MAX }), "[{t0}, {t1}]");
        }
        // About 1.6e6 quarter lunations per 1e12 s: finite, but above the bound.
        let long = spring_neap(&sys, 0, 0.0, 1e14);
        assert!(matches!(long, Err(SkyError::ScanTooLong { steps }) if steps > MAX_TOTAL_SCAN_STEPS && steps < u64::MAX), "{long:?}");
    }

    #[test]
    fn a_short_spring_neap_window_past_the_exact_index_range_is_refused() {
        let sys = earth();
        // Only thousands of steps long, but the indices themselves do not fit in i64.
        for (t0, t1) in [(1e25, 1.000_000_000_000_001e25), (-1.000_000_000_000_001e25, -1e25)] {
            let r = spring_neap(&sys, 0, t0, t1);
            assert!(matches!(r, Err(SkyError::Invalid(_))), "[{t0}, {t1}]: {r:?}");
        }
    }

    #[test]
    fn a_tide_window_past_the_exact_index_range_is_refused_and_a_runaway_one_too() {
        let sys = earth();
        let c = coast_response(&sys, &CoastPoint { lat: 30.0, lon: 40.0, ..Default::default() }).unwrap();
        for (t0, t1) in [(1e25, 1.000_000_000_000_001e25), (-1.000_000_000_000_001e25, -1e25)] {
            let r = tide_extrema(&sys, &c, t0, t1);
            assert!(matches!(r, Err(SkyError::Invalid(_))), "[{t0}, {t1}]: {r:?}");
        }
        assert_eq!(tide_extrema(&sys, &c, 0.0, 1e300), Err(SkyError::ScanTooLong { steps: u64::MAX }));
    }
}
